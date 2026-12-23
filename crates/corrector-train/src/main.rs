//! Builds one language file: `corrector-train <data dir> <en|es> <output> [held-out sentences output]`.
//! The data directory is filled by `fetch.sh`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;

use corrector_core::model::{COMMA, COST_STEPS, FLAG_CANDIDATE, NUMBER, QUESTION, SPECIAL, START, STOP};
use corrector_core::text::{Case, Item, fold, items};
use rayon::prelude::*;
use spellbook::Dictionary;

const MAX_WORDS: usize = 200_000;
const MAX_NGRAM_WORDS: usize = u16::MAX as usize;
/// The big list was counted on roughly this many times more text.
const BIG_LIST_SCALE: u64 = 5;
const MIN_WORD_COUNT: u64 = 3;
const MIN_BIGRAM_COUNT: u32 = 3;
const MIN_TRIGRAM_COUNT: u32 = 4;
const DISCOUNT: f64 = 0.75;

struct Lexicon {
    own: Dictionary,
    other: Vec<Dictionary>,
    extra: HashSet<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Unknown,
    Recognised,
    Candidate,
}

impl Lexicon {
    fn status(&self, word: &str) -> Status {
        // Single letters are in the dictionaries as abbreviations.
        let is_letter = word.chars().count() == 1 && !["a", "i", "y", "o", "e", "u", "q", "k"].contains(&word);
        if is_letter || word.starts_with('\'') || word.ends_with('\'') {
            return Status::Unknown;
        }
        if self.extra.contains(word) || self.own.check(word) {
            return Status::Candidate;
        }
        let mut letters = word.chars();
        let capitalised: String = letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect();
        if self.own.check(&capitalised) || self.other.iter().any(|d| d.check(word) || d.check(&capitalised)) {
            return Status::Recognised;
        }
        Status::Unknown
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (dir, language, output) = (&args[1], args[2].as_str(), &args[3]);
    let read = |path: String| fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let read_text = |path: String| String::from_utf8_lossy(&read(path)).into_owned();
    let dictionary = |name: &str| {
        Dictionary::new(&read_text(format!("{dir}/hun/{name}.aff")), &read_text(format!("{dir}/hun/{name}.dic")))
            .unwrap()
    };
    let extra = if language == "en" { include_str!("../words/en.txt") } else { include_str!("../words/es.txt") };
    let mut extra: HashSet<String> = extra.split_whitespace().map(str::to_owned).collect();
    if language == "en" {
        // SymSpell's list is already cleaned, and has words the dictionaries lack.
        extra.extend(
            read_text(format!("{dir}/freq82k.txt"))
                .lines()
                .take(60_000)
                .filter_map(|l| l.split(' ').next())
                .map(|w| w.trim_start_matches('\u{feff}').to_owned()),
        );
    }
    let lexicon = Lexicon {
        own: dictionary(if language == "en" { "gb" } else { "es" }),
        other: if language == "en" { vec![dictionary("us")] } else { vec![] },
        extra,
    };

    let mut lines: Vec<String> = Vec::new();
    for source in ["tatoeba", "subs"] {
        let text = read_text(format!("{dir}/{source}/{language}.txt"));
        lines.extend(
            text.lines()
                .map(|l| l.trim_start_matches(['-', ' ']).trim())
                .filter(|l| !l.is_empty() && !l.contains(['[', '{', '<', '#', '♪', '*', '\u{fffd}']))
                .map(str::to_owned),
        );
    }
    lines.par_sort_unstable();
    lines.dedup();

    let (held_out, train): (Vec<String>, Vec<String>) = lines.into_iter().partition(|line| {
        let mut hasher = DefaultHasher::new();
        line.to_lowercase().hash(&mut hasher);
        hasher.finish().is_multiple_of(100)
    });
    if let Some(path) = args.get(4) {
        fs::write(path, held_out.join("\n")).unwrap();
    }

    let sentences: Vec<Vec<Item>> = train.par_iter().map(|line| items(&line.chars().collect::<Vec<_>>())).collect();
    let corpus_counts = sentences
        .par_iter()
        .fold(HashMap::<&str, u64>::new, |mut counts, sentence| {
            for item in sentence {
                if let Item::Word { lower, .. } = item {
                    *counts.entry(lower).or_default() += 1
                }
            }
            counts
        })
        .reduce(HashMap::new, |mut a, b| {
            for (k, v) in b {
                *a.entry(k).or_default() += v
            }
            a
        });

    // The big list knows more words than the sample, but only the sample has the right word breaks.
    let big_list = read_text(format!("{dir}/freq/{language}.txt"));
    let mut counts: HashMap<&str, u64> = big_list
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(w, n)| (w, n.parse::<u64>().unwrap_or(0) / BIG_LIST_SCALE))
        .filter(|(_, n)| *n > 0)
        .collect();
    for (word, n) in &corpus_counts {
        let entry = counts.entry(word).or_default();
        *entry = (*entry).max(*n);
    }
    for word in &lexicon.extra {
        let entry = counts.entry(word).or_default();
        *entry = (*entry).max(MIN_WORD_COUNT);
    }
    let mut words: Vec<(&str, u64, Status)> = counts
        .into_par_iter()
        .filter(|(w, n)| {
            *n >= MIN_WORD_COUNT && w.chars().count() <= 28 && w.chars().all(|c| c.is_alphabetic() || c == '\'')
        })
        .map(|(w, n)| (w, n, lexicon.status(w)))
        .filter(|w| w.2 != Status::Unknown)
        .collect();
    words.par_sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    words.truncate(MAX_WORDS);
    let total: u64 = words.iter().map(|w| w.1).sum();
    let ids: HashMap<&str, u32> = words.iter().enumerate().map(|(i, w)| (w.0, (i + SPECIAL.len()) as u32)).collect();
    let folded: HashSet<String> = words.iter().map(|w| fold(w.0).replace('\'', "")).collect();

    // A line with "tambien" or "dont" was typed without accents or apostrophes, so its other words mislead too.
    let is_careless = |s: &Vec<Item>| {
        s.iter().any(|item| {
            matches!(item, Item::Word { lower, case: Case::Lower, .. }
        if !ids.contains_key(lower.as_str()) && folded.contains(&fold(lower)))
        })
    };
    let limit = MAX_NGRAM_WORDS as u32;
    let streams: Vec<Vec<u16>> = sentences
        .par_iter()
        .filter(|s| !is_careless(s))
        .flat_map_iter(|sentence| {
            let mut streams = Vec::new();
            let mut current = vec![START as u16];
            for item in sentence {
                let id = match item {
                    Item::Word { lower, .. } => ids.get(lower.as_str()).copied().filter(|&id| id < limit).unwrap_or(0),
                    Item::Number => NUMBER,
                    Item::Comma => COMMA,
                    Item::Question => QUESTION,
                    Item::Stop => STOP,
                    Item::Opaque { .. } => 0,
                };
                current.push(id as u16);
                if matches!(item, Item::Question | Item::Stop) {
                    streams.push(std::mem::replace(&mut current, vec![START as u16]));
                }
            }
            if current.len() > 1 {
                streams.push(current)
            }
            streams
        })
        .collect();
    eprintln!(
        "{language}: {} words, {} sentences, {} skipped lines",
        words.len(),
        streams.len(),
        sentences.par_iter().filter(|s| is_careless(s)).count()
    );

    let mut trigrams: Vec<u64> = streams
        .par_iter()
        .flat_map_iter(|s| s.windows(3).map(|w| u64::from(w[0]) << 32 | u64::from(w[1]) << 16 | u64::from(w[2])))
        .collect();
    let mut bigrams: Vec<u64> =
        streams.par_iter().flat_map_iter(|s| s.windows(2).map(|w| u64::from(w[0]) << 16 | u64::from(w[1]))).collect();
    trigrams.par_sort_unstable();
    bigrams.par_sort_unstable();
    let trigrams = runs(&trigrams);
    let raw_bigrams = runs(&bigrams);

    // Kneser-Ney: lower orders count in how many different contexts a word appears, not how often.
    let v = (words.len() + SPECIAL.len()).min(MAX_NGRAM_WORDS);
    let mut tails: Vec<u64> = trigrams.par_iter().map(|t| t.0 & 0xFFFF_FFFF).collect();
    tails.par_sort_unstable();
    let tails: HashMap<u64, u32> = runs(&tails).into_iter().collect();
    let mut heads = vec![0u64; v];
    for (key, _) in &raw_bigrams {
        heads[(key & 0xFFFF) as usize] += 1
    }
    let heads_total: u64 = heads.iter().sum();
    let raw = |id: usize| if id < SPECIAL.len() { 1e-9 } else { words[id - SPECIAL.len()].1 as f64 / total as f64 };
    let unigram: Vec<f64> = (0..words.len() + SPECIAL.len())
        .map(|id| {
            if id < v && heads[id] > 0 {
                (heads[id] as f64 - DISCOUNT) / heads_total as f64 + 0.05 * raw(id)
            } else {
                0.05 * raw(id)
            }
        })
        .collect();

    let mut file = Tables::default();
    let mut unigram_backoff = Vec::new();
    let mut kept_bigrams: HashMap<u32, f64> = HashMap::new();
    let mut trigram_groups: HashMap<u32, &[(u64, u32)]> = HashMap::new();
    for group in trigrams.chunk_by(|a, b| a.0 >> 16 == b.0 >> 16) {
        trigram_groups.insert((group[0].0 >> 16) as u32, group);
    }
    let mut groups = raw_bigrams.chunk_by(|a, b| a.0 >> 16 == b.0 >> 16).peekable();
    let mut pairs = Vec::new();
    for first in 0..v as u64 {
        file.bigram_start.push(pairs.len() as u32);
        let Some(group) = groups.next_if(|g| g[0].0 >> 16 == first) else {
            unigram_backoff.push(1.0);
            continue;
        };
        // Nothing comes before the start marker, so it has no contexts to count.
        let count = |b: &(u64, u32)| {
            f64::from(if first == u64::from(START) { b.1 } else { tails.get(&b.0).copied().unwrap_or(1) })
        };
        let sum: f64 = group.iter().map(count).sum();
        let kept: Vec<_> = group.iter().filter(|b| b.1 >= MIN_BIGRAM_COUNT).collect();
        let backoff = 1.0 - kept.iter().map(|b| (count(b) - DISCOUNT) / sum).sum::<f64>();
        unigram_backoff.push(backoff);
        for b in kept {
            let second = (b.0 & 0xFFFF) as usize;
            let p = (count(b) - DISCOUNT) / sum + backoff * unigram[second];
            kept_bigrams.insert(b.0 as u32, p);
            pairs.push(b.0 as u32);
            file.bigram_word.push(second as u16);
            file.bigram.push(cost(p));
        }
    }
    file.bigram_start.push(pairs.len() as u32);
    for pair in &pairs {
        file.trigram_start.push(file.trigram.len() as u32);
        let Some(group) = trigram_groups.get(pair) else {
            file.bigram_backoff.push(0);
            continue;
        };
        let sum: f64 = group.iter().map(|t| f64::from(t.1)).sum();
        let kept: Vec<_> = group.iter().filter(|t| t.1 >= MIN_TRIGRAM_COUNT).collect();
        let backoff = 1.0 - kept.iter().map(|t| (f64::from(t.1) - DISCOUNT) / sum).sum::<f64>();
        file.bigram_backoff.push(cost(backoff));
        for t in kept {
            let (second, third) = ((pair & 0xFFFF) as usize, (t.0 & 0xFFFF) as usize);
            let lower = kept_bigrams.get(&(t.0 as u32)).copied().unwrap_or(unigram_backoff[second] * unigram[third]);
            file.trigram_word.push(third as u16);
            file.trigram.push(cost((f64::from(t.1) - DISCOUNT) / sum + backoff * lower));
        }
    }
    file.trigram_start.push(file.trigram.len() as u32);

    let all: Vec<(&str, bool)> =
        SPECIAL.iter().map(|s| (*s, false)).chain(words.iter().map(|w| (w.0, w.2 == Status::Candidate))).collect();
    let mut by_fold: Vec<u32> = (0..all.len() as u32).collect();
    by_fold.par_sort_by_cached_key(|&i| fold(all[i as usize].0));

    let mut out = Vec::new();
    put32(&mut out, &[all.len() as u32, v as u32, file.bigram.len() as u32, file.trigram.len() as u32]);
    let mut offset = 0;
    put32(&mut out, &[0]);
    for (word, _) in &all {
        offset += word.len() as u32;
        put32(&mut out, &[offset])
    }
    for (word, _) in &all {
        out.extend(word.as_bytes())
    }
    out.extend(all.iter().map(|w| if w.1 { FLAG_CANDIDATE } else { 0 }));
    out.extend(unigram.iter().map(|&p| cost(p)));
    out.extend(unigram_backoff.iter().map(|&p| cost(p)));
    put32(&mut out, &file.bigram_start);
    out.extend(file.bigram_word.iter().flat_map(|w| w.to_le_bytes()));
    out.extend(&file.bigram);
    out.extend(&file.bigram_backoff);
    put32(&mut out, &file.trigram_start);
    out.extend(file.trigram_word.iter().flat_map(|w| w.to_le_bytes()));
    out.extend(&file.trigram);
    put32(&mut out, &by_fold);
    fs::File::create(output).unwrap().write_all(&out).unwrap();
    eprintln!(
        "{language}: {} bigrams, {} trigrams, {:.1} MB",
        file.bigram.len(),
        file.trigram.len(),
        out.len() as f64 / 1e6
    );
}

#[derive(Default)]
struct Tables {
    bigram_start: Vec<u32>,
    bigram_word: Vec<u16>,
    bigram: Vec<u8>,
    bigram_backoff: Vec<u8>,
    trigram_start: Vec<u32>,
    trigram_word: Vec<u16>,
    trigram: Vec<u8>,
}

fn runs(sorted: &[u64]) -> Vec<(u64, u32)> {
    sorted.chunk_by(|a, b| a == b).map(|run| (run[0], run.len() as u32)).collect()
}

fn cost(p: f64) -> u8 {
    (-p.max(1e-12).ln() * f64::from(COST_STEPS)).round().clamp(0.0, 255.0) as u8
}

fn put32(out: &mut Vec<u8>, values: &[u32]) {
    out.extend(values.iter().flat_map(|v| v.to_le_bytes()));
}
