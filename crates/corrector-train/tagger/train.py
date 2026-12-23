"""Trains the tagger. python train.py <tagger dir> <run name> [steps] [init from run] [examples]"""
import json, math, sys, time
from pathlib import Path
import numpy as np, torch, torch.nn as nn, torch.nn.functional as F

CASES, CLOSING, OPENING, WORD_SIZE = 3, 9, 4, 160
KEEP, DELETE, REPLACE = 0, 1, 2
FIRST_WORD = 2


class Layer(nn.Module):
    def __init__(self, size, heads, inner):
        super().__init__()
        self.heads = heads
        self.q, self.k, self.v, self.o = (nn.Linear(size, size) for _ in range(4))
        self.attention_norm, self.norm = nn.LayerNorm(size, 1e-12), nn.LayerNorm(size, 1e-12)
        self.up, self.down = nn.Linear(size, inner), nn.Linear(inner, size)

    def forward(self, x, mask, drop):
        b, n, d = x.shape
        q, k, v = (f(x).view(b, n, self.heads, -1).transpose(1, 2) for f in (self.q, self.k, self.v))
        a = F.scaled_dot_product_attention(q, k, v, mask).transpose(1, 2).reshape(b, n, d)
        x = self.attention_norm(x + F.dropout(self.o(a), drop, self.training))
        return self.norm(x + F.dropout(self.down(F.gelu(self.up(x))), drop, self.training))


class Tagger(nn.Module):
    def __init__(self, subwords, words, inserts, size=384, layers=12, heads=12, inner=1536):
        super().__init__()
        self.shape = dict(subwords=subwords, words=words, inserts=inserts, size=size, layers=layers, heads=heads, inner=inner)
        self.embed, self.position = nn.Embedding(subwords, size), nn.Embedding(512, size)
        self.norm = nn.LayerNorm(size, 1e-12)
        self.layers = nn.ModuleList(Layer(size, heads, inner) for _ in range(layers))
        self.join = nn.Linear(2 * size, size)
        self.action = nn.Linear(size, 3)
        self.case, self.closing = nn.Linear(size, CASES), nn.Linear(size, CLOSING)
        self.opening, self.insert = nn.Linear(size, OPENING), nn.Linear(size, inserts)
        self.word = nn.Linear(size, WORD_SIZE)
        self.vocabulary = nn.Linear(WORD_SIZE, words)

    def forward(self, ids, mask, rows, first, last, drop=0.0):
        x = self.norm(self.embed(ids) + self.position.weight[: ids.shape[1]])
        for layer in self.layers:
            x = layer(x, mask[:, None, None, :], drop)
        x = F.gelu(self.join(torch.cat([x[rows, first], x[rows, last]], -1)))
        return x


def load_base(model, folder):
    state = torch.load(folder / "base/pytorch_model.bin", map_location="cpu", weights_only=True)
    state = {k.removeprefix("bert."): v for k, v in state.items()}
    ids = [int(line.split("\t")[0]) for line in (folder / "subwords.txt").read_text("utf-8").split("\n") if line]
    e = "embeddings."
    with torch.no_grad():
        types = state.get(e + "token_type_embeddings.weight")
        model.embed.weight.copy_(state[e + "word_embeddings.weight"][ids] + (types[0] if types is not None else 0))
        model.position.weight.copy_(state[e + "position_embeddings.weight"][:512])
        copy = lambda m, name: (m.weight.copy_(state[name + ".weight"]), m.bias.copy_(state[name + ".bias"]))
        copy(model.norm, e + "LayerNorm")
        for i, layer in enumerate(model.layers):
            p = f"encoder.layer.{i}."
            for m, name in [(layer.q, "attention.self.query"), (layer.k, "attention.self.key"), (layer.v, "attention.self.value"),
                            (layer.o, "attention.output.dense"), (layer.attention_norm, "attention.output.LayerNorm"),
                            (layer.up, "intermediate.dense"), (layer.down, "output.dense"), (layer.norm, "output.LayerNorm")]:
                copy(m, p + name)


class Data:
    def __init__(self, folder):
        read = lambda name, kind, width: np.memmap(folder / f"{name}.bin", kind, "r").reshape(-1, width) if width > 1 else np.memmap(folder / f"{name}.bin", kind, "r")
        self.subwords, self.counts = read("subwords", np.uint16, 1), np.array(read("counts", np.uint16, 2)).astype(np.int64)
        self.ends, self.words, self.marks = read("ends", np.uint16, 2), read("words", np.uint32, 1), read("marks", np.uint8, 4)
        self.starts = np.concatenate([[[0, 0]], np.cumsum(self.counts, 0)])

    def batches(self, tokens, random):
        """Texts of similar length together."""
        order = random.permutation(len(self.counts))
        for chunk in np.array_split(order, max(1, len(order) // 50_000)):
            chunk = chunk[np.argsort(self.counts[chunk, 0], kind="stable")]
            batches, at = [], 0
            while at < len(chunk):
                size = max(1, tokens // int(self.counts[chunk[min(at + 256, len(chunk) - 1)], 0]))
                batches.append(chunk[at : at + size])
                at += size
            for i in random.permutation(len(batches)):
                yield self.collate(batches[i])

    def collate(self, batch):
        length = int(self.counts[batch, 0].max())
        length = (length + 7) // 8 * 8
        ids = np.zeros((len(batch), length), np.int64)
        mask = np.zeros((len(batch), length), bool)
        rows, ends, words, marks = [], [], [], []
        for row, i in enumerate(batch):
            (s, w), (n, m) = self.starts[i], self.counts[i]
            ids[row, :n], mask[row, :n] = self.subwords[s : s + n], True
            rows.append(np.full(m, row)), ends.append(self.ends[w : w + m]), words.append(self.words[w : w + m]), marks.append(self.marks[w : w + m])
        t = lambda parts: torch.from_numpy(np.concatenate(parts).astype(np.int64)).pin_memory()
        return [torch.from_numpy(ids).pin_memory(), torch.from_numpy(mask).pin_memory(), t(rows), t(ends), t(words), t(marks)]


def losses(model, batch, drop):
    ids, mask, rows, ends, words, marks = (t.cuda(non_blocking=True) for t in batch)
    with torch.autocast("cuda", torch.bfloat16):
        x = model(ids, mask, rows, ends[:, 0], ends[:, 1], drop)
        action = words.clamp(max=REPLACE)
        changed = action == REPLACE
        out = [model.action(x), model.case(x), model.closing(x), model.opening(x), model.insert(x)]
        choice = model.vocabulary(model.word(x[changed]))
    targets = [action, *marks.unbind(1)]
    parts = [F.cross_entropy(o.float(), t) for o, t in zip(out, targets)]
    choices = words[changed] - FIRST_WORD
    # Per word of the text, like the others.
    parts.append(F.cross_entropy(choice.float(), choices, reduction="sum") / len(words))
    return parts, out, targets, choice, choices


@torch.no_grad()
def evaluate(model, data):
    model.eval()
    right, found, made, picks, total, sums = 0, 0, 0, 0, 0, np.zeros(6)
    batches = 0
    for batch in data.batches(16000, np.random.default_rng(0)):
        parts, out, targets, choice, choices = losses(model, batch, 0)
        sums += [p.item() for p in parts]; batches += 1
        a, t = out[0].argmax(-1), targets[0]
        good = a == t
        ok = torch.ones_like(t, dtype=torch.bool); ok[t == REPLACE] = choice.argmax(-1) == choices
        found += ((t != KEEP) & good & ok).sum().item(); made += (a != KEEP).sum().item(); total += (t != KEEP).sum().item()
        picks += ok[t == REPLACE].sum().item(); right += (t == REPLACE).sum().item()
        if batches >= 60: break
    model.train()
    names = "action case closing opening insert word".split()
    return dict(recall=found / total, precision=found / made, choice=picks / right, **dict(zip(names, (sums / batches).round(4).tolist())))


def main():
    folder, name = Path(sys.argv[1]), sys.argv[2]
    steps = int(sys.argv[3]) if len(sys.argv) > 3 else 40_000
    count = lambda file: len((folder / file).read_text("utf-8").split("\n"))
    torch.backends.cuda.matmul.allow_tf32 = True
    torch.manual_seed(1)
    model = Tagger(sum(1 for line in (folder / "subwords.txt").read_text("utf-8").split("\n") if line), count("words.txt"), count("inserts.txt"))
    if len(sys.argv) > 4:
        model.load_state_dict(torch.load(folder / f"{sys.argv[4]}.pt", weights_only=True)["model"])
    else:
        load_base(model, folder)
    model.cuda().train()
    new = {"join", "action", "case", "closing", "opening", "insert", "word", "vocabulary"}
    groups = [[p for n, p in model.named_parameters() if (n.split(".")[0] in new) == is_new] for is_new in (False, True)]
    rate = 1.5e-4 if len(sys.argv) <= 4 else 6e-5
    optimizer = torch.optim.AdamW([dict(params=groups[0], lr=rate), dict(params=groups[1], lr=4 * rate)], weight_decay=0.01, fused=True)
    schedule = torch.optim.lr_scheduler.LambdaLR(optimizer, lambda s: min((s + 1) / 1000, max(0.0, (steps - s) / steps)))
    train, dev = Data(folder / (sys.argv[5] if len(sys.argv) > 5 else "train")), Data(folder / "dev")
    print(f"{len(train.counts)} texts, {sum(p.numel() for p in model.parameters()) / 1e6:.1f}M parameters", flush=True)

    import queue, threading
    waiting = queue.Queue(32)
    def feed(seed):
        random = np.random.default_rng(seed)
        while True:
            for batch in train.batches(8000, random):
                waiting.put(batch)
    for seed in range(3):
        threading.Thread(target=feed, args=(seed,), daemon=True).start()

    started, recent = time.time(), []
    for step in range(1, steps + 1):
        parts = losses(model, waiting.get(), 0.05)[0]
        loss = sum(parts)
        optimizer.zero_grad(set_to_none=True)
        loss.backward()
        nn.utils.clip_grad_norm_(model.parameters(), 1.0)
        optimizer.step(); schedule.step()
        if step % 50 == 0: recent.append(loss.item())
        if step in (200, 1000) or step % 2500 == 0 or step == steps:
            print(step, f"{time.time() - started:.0f}s", f"loss {np.mean(recent):.4f}", evaluate(model, dev), flush=True)
            recent = []
            torch.save(dict(model=model.state_dict(), shape=model.shape), folder / f"{name}.pt")


if __name__ == "__main__":
    main()
