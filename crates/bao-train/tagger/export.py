"""Packs a trained tagger into one small file. python export.py <tagger dir> <run name> <output file>"""
import struct, sys
from pathlib import Path
import torch

folder, name, output = Path(sys.argv[1]), sys.argv[2], sys.argv[3]
saved = torch.load(folder / f"{name}.pt", map_location="cpu", weights_only=True)
model, shape = {k: v.float() for k, v in saved["model"].items()}, saved["shape"]
read = lambda file: (folder / file).read_text("utf-8")
subwords = [line.split("\t")[1:] for line in read("subwords.txt").split("\n") if line]
words, inserts = read("words.txt").split("\n"), read("inserts.txt").split("\n")
assert inserts[0] == "" and len(words) == shape["words"] and len(inserts) == shape["inserts"]

out = open(output, "wb")
number = lambda n: out.write(struct.pack("<I", n))


def numbers(values):
    number(len(values)); out.write(values.numpy().astype("<f4").tobytes())


def packed(key):
    values = model[key]
    scales = values.abs().amax(1).clamp(min=1e-9) / 127
    number(values.shape[1]); numbers(scales)
    out.write((values / scales[:, None]).round().to(torch.int8).numpy().tobytes())


def linear(key):
    packed(key + ".weight"); numbers(model[key + ".bias"])


def norm(key):
    numbers(model[key + ".weight"]); numbers(model[key + ".bias"])


text = "\n\n".join(["\n".join(f"{p}\t{float(s):.2f}" for p, s in subwords), "\n".join(words), "\n".join(inserts[1:])]).encode()
number(len(text)); out.write(text)
number(shape["layers"]); number(shape["heads"])
packed("embed.weight"); packed("position.weight"); norm("norm")
for i in range(shape["layers"]):
    for part in ("q", "k", "v", "o"): linear(f"layers.{i}.{part}")
    norm(f"layers.{i}.attention_norm")
    linear(f"layers.{i}.up"); linear(f"layers.{i}.down")
    norm(f"layers.{i}.norm")
for part in ("join", "action", "case", "closing", "opening", "insert", "word"): linear(part)
packed("vocabulary.weight"); numbers(model["vocabulary.bias"])
print(f"{out.tell() / 1e6:.1f} MB")
