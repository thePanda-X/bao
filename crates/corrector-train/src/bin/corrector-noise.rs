//! Makes training data for the tagger: clean sentences, typed the way people type.
//! `corrector-noise vocabulary <data dir> <tagger dir>` chooses the subwords and words it knows.
//! `corrector-noise examples <data dir> <tagger dir> <count> <name>` writes examples. The name "dev" uses held-out lines.
//! `corrector-noise show <data dir> <tagger dir> <count>` prints some.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufWriter, Write};

use corrector_core::model::{Model, SPECIAL};
use corrector_core::tagger::{
    self, CAPITAL, CLOSING, DELETE, FIRST_WORD, Input, KEEP, LOWER, OPENING, OTHER_CASE, Subwords,
};
use corrector_core::text::{fold, fold_char};
use corrector_core::{families, small_words};
use rayon::prelude::*;

const SUBWORDS: usize = 30_000;
const ENGLISH_WORDS: usize = 45_000;
const SPANISH_WORDS: usize = 65_000;
const PHRASES: usize = 2_500;
const MAX_WORDS: usize = 90;

/// Meant, then how people write it. More likely than other mistakes.
const CONFUSED: &str = include_str!("../../words/confused.txt");
/// Stay as they are although they are no words, so that the tagger learns to leave slang alone.
const SLANG: [&[&str]; 2] = [
    &["idk", "lol", "thx", "tbh", "btw", "omg", "pls", "tmrw", "imo", "ok", "haha", "nah", "ty", "np", "asap", "bro"],
    &[
        "jaja", "jajaja", "tb", "ok", "vale", "porfa", "bro", "xd", "idk", "lol", "finde", "thx", "pq", "uff", "tio",
        "pls",
    ],
];
const ARTICLES: &[&str] = &["el", "la", "los", "las", "un", "una", "unos", "unas"];
const LOANS: &[&str] = &[
    "meeting",
    "deploy",
    "link",
    "mail",
    "call",
    "feedback",
    "team",
    "server",
    "bug",
    "update",
    "post",
    "like",
    "show",
    "software",
    "manager",
    "project",
    "file",
    "backend",
    "frontend",
    "branch",
    "commit",
    "merge",
    "test",
    "sprint",
    "ticket",
    "plan",
    "chat",
    "stream",
    "gym",
    "party",
    "email",
    "report",
    "script",
    "build",
    "release",
    "startup",
    "marketing",
    "brief",
    "deadline",
    "daily",
    "review",
    "setup",
    "cluster",
    "endpoint",
    "token",
    "framework",
];
const SPURIOUS: [&[&str]; 2] =
    [&["a", "the", "to", "of", "am", "is", "that", "it"], &["de", "la", "el", "que", "a", "se", "un", "en"]];

/// Endings that one word takes in turn. Exchanging them makes a grammar mistake.
const ENDINGS: [&[&str]; 2] = [
    &["|s", "|es", "y|ies", "|ed|ing|s", "e|ed|es|ing", "|er|est", "y|ied|ies|ying", "e|er|est"],
    &[
        "o|a|os|as",
        "|s",
        "|es",
        "or|ora|ores|oras",
        "e|es",
        "ón|ones",
        "és|esa|eses|esas",
        "o|as|a|amos|áis|an",
        "o|es|e|emos|éis|en",
        "o|es|e|imos|ís|en",
        "é|aste|ó|amos|aron",
        "í|iste|ió|imos|ieron",
        "aba|abas|ábamos|aban",
        "ía|ías|íamos|ían",
        "aría|arías|aríamos|arían",
        "ería|erías|eríamos|erían",
        "iría|irías|iríamos|irían",
        "aré|arás|ará|aremos|arán",
        "eré|erás|erá|eremos|erán",
        "iré|irás|irá|iremos|irán",
        "ar|ando|ado",
        "er|iendo|ido",
        "ir|iendo|ido",
        "ar|o|a",
        "er|e|en",
        "ado|ada|ados|adas",
        "ara|aras|aran",
        "iera|ieras|ieran",
        "iera|ería|erían",
        "ara|aría|arían",
        "iera|iría|irían",
    ],
];

struct Random(u64);

impl Random {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % below
    }
    fn chance(&mut self, probability: f64) -> bool {
        self.next(1_000_000) < (probability * 1e6) as usize
    }
    fn pick<'a, T>(&mut self, all: &'a [T]) -> &'a T {
        &all[self.next(all.len())]
    }
}

struct Vocabulary {
    subwords: Subwords,
    words: HashMap<String, u32>,
    inserts: HashMap<String, u8>,
    siblings: HashMap<String, Vec<String>>,
    relatives: HashMap<String, Vec<String>>,
    confused: HashMap<String, Vec<String>>,
    recognised: HashSet<String>,
    phrases: HashSet<String>,
}

fn read(path: String) -> String {
    String::from_utf8_lossy(&fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))).into_owned()
}

fn models() -> [Model; 2] {
    [
        Model::new(include_bytes!("../../../corrector-core/data/en.bin")),
        Model::new(include_bytes!("../../../corrector-core/data/es.bin")),
    ]
}

fn recognised() -> HashSet<String> {
    let models = models();
    models.iter().flat_map(|m| (SPECIAL.len() as u32..m.word_count() as u32).map(|i| m.word(i).to_owned())).collect()
}

/// The rule that `corrector-train` uses too, so that no test sentence is trained on.
fn is_held_out(line: &str) -> bool {
    let mut hasher = DefaultHasher::new();
    line.to_lowercase().hash(&mut hasher);
    hasher.finish().is_multiple_of(100)
}

/// Clean text in one language. Each group is one source, in its original order.
struct Corpus {
    single: Vec<String>,
    dialogue: Vec<String>,
    articles: Vec<String>,
}

fn is_clean(line: &str, is_spanish: bool, recognised: &HashSet<String>) -> bool {
    let starts_well =
        line.chars().find(|c| !"¿¡\"".contains(*c)).is_some_and(|c| c.is_uppercase() || c.is_ascii_digit());
    if !starts_well
        || !line.ends_with(['.', '?', '!'])
        || line.contains("...")
        || line.contains(|c: char| "[{<#♪*\u{fffd}…_|~=\\^".contains(c))
        || line.split_whitespace().count() > 70
    {
        return false;
    }
    if is_spanish
        && (line.matches('?').count() != line.matches('¿').count()
            || line.matches('!').count() != line.matches('¡').count())
    {
        return false;
    }
    let characters: Vec<char> = line.chars().collect();
    Input::word_ranges(&characters).into_iter().all(|range| {
        let word: String = characters[range].iter().collect();
        !word.chars().all(|c| c.is_alphabetic() || c == '\'')
            || word.chars().next().is_some_and(char::is_uppercase)
            || recognised.contains(&word.to_lowercase())
    })
}

fn corpus(dir: &str, tagger: &str, language: &str, recognised: &HashSet<String>, wants_held_out: bool) -> Corpus {
    let is_spanish = language == "es";
    let clean = |text: String, fix: bool| -> Vec<String> {
        let lines: Vec<&str> = text.lines().collect();
        lines
            .par_iter()
            .map(|line| {
                let line = if fix { line.trim_start_matches(['-', ' ']).trim() } else { line.trim() };
                let line = line.replace(['\u{2019}', '`'], "'").replace(['“', '”', '«', '»'], "\"");
                // An empty line marks a break between lines that belong together.
                if is_held_out(&line) == wants_held_out && is_clean(&line, is_spanish, recognised) {
                    line
                } else {
                    String::new()
                }
            })
            .collect()
    };
    let mut single = clean(read(format!("{dir}/tatoeba/{language}.txt")), false);
    single.retain(|line| !line.is_empty());
    let dialogue = clean(read(format!("{dir}/subs/{language}.txt")), true);
    let mut articles: Vec<String> = clean(read(format!("{tagger}/gv/{language}.txt")), false);
    articles.retain(|line| line.split_whitespace().count() >= 5);
    Corpus { single, dialogue, articles }
}

impl Corpus {
    fn text(&self, random: &mut Random) -> String {
        match random.next(100) {
            0..30 => {
                // Shorter texts are what people type most.
                let count = 1 + random.next(2) * random.next(3);
                (0..count).map(|_| random.pick(&self.single).as_str()).collect::<Vec<_>>().join(" ")
            }
            30..70 => loop {
                let start = random.next(self.dialogue.len());
                let count = 1 + random.next(6);
                let lines: Vec<&str> = self.dialogue[start..]
                    .iter()
                    .take(count)
                    .take_while(|l| !l.is_empty())
                    .map(String::as_str)
                    .collect();
                if !lines.is_empty() {
                    return lines.join(" ");
                }
            },
            _ => {
                let start = random.next(self.articles.len());
                self.articles[start..].iter().take(1 + random.next(2)).map(String::as_str).collect::<Vec<_>>().join(" ")
            }
        }
    }
}

fn choose_vocabulary(dir: &str, tagger: &str) {
    let recognised = recognised();
    let models = models();
    let mut words: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (model, count) in models.iter().zip([ENGLISH_WORDS, SPANISH_WORDS]) {
        let candidates = (SPECIAL.len() as u32..model.word_count() as u32).filter(|&i| model.is_candidate(i));
        words.extend(candidates.take(count).map(|i| model.word(i).to_owned()).filter(|w| seen.insert(w.clone())));
    }

    let json: serde_json::Value = serde_json::from_str(&read(format!("{tagger}/base/tokenizer.json"))).unwrap();
    let all: Vec<(String, f32)> = json["model"]["vocab"]
        .as_array()
        .unwrap()
        .iter()
        .map(|pair| (pair[0].as_str().unwrap().to_owned(), pair[1].as_f64().unwrap() as f32))
        .collect();
    // Its numbers do not fit in 16 bits, so this counts pieces by name.
    let scores: HashMap<&str, f32> = all.iter().map(|(piece, score)| (piece.as_str(), *score)).collect();
    let split = |word: &str| -> Vec<String> {
        let characters: Vec<char> = word.chars().collect();
        let mut best = vec![(f32::MIN, 0); characters.len() + 1];
        best[0].0 = 0.0;
        for end in 1..=characters.len() {
            for start in end.saturating_sub(16)..end {
                let piece: String = characters[start..end].iter().collect();
                let score = scores.get(piece.as_str()).copied().unwrap_or(if end - start == 1 {
                    -30.0
                } else {
                    f32::MIN / 4.0
                });
                if best[start].0 + score > best[end].0 {
                    best[end] = (best[start].0 + score, start);
                }
            }
        }
        let (mut pieces, mut at) = (Vec::new(), characters.len());
        while at > 0 {
            pieces.push(characters[best[at].1..at].iter().collect());
            at = best[at].1;
        }
        pieces
    };

    let mut word_counts: HashMap<String, u64> = HashMap::new();
    let mut pairs: HashMap<String, u64> = HashMap::new();
    let mut mark_counts: HashMap<char, u64> = HashMap::new();
    for language in ["en", "es"] {
        let corpus = corpus(dir, tagger, language, &recognised, false);
        let lines = corpus.single.iter().chain(&corpus.articles).chain(corpus.dialogue.iter().step_by(3));
        for line in lines {
            for c in line.chars().filter(|c| !c.is_alphanumeric() && !c.is_whitespace()) {
                *mark_counts.entry(c).or_default() += 1;
            }
            let tokens: Vec<&str> =
                line.split_whitespace().map(|t| t.trim_matches(|c: char| !c.is_alphanumeric())).collect();
            for token in &tokens {
                *word_counts.entry((*token).to_owned()).or_default() += 1;
            }
            for pair in line.split_whitespace().collect::<Vec<_>>().windows(2) {
                if pair.iter().all(|w| w.chars().all(|c| c.is_lowercase() || c == '\'')) {
                    *pairs.entry(pair.join(" ")).or_default() += 1;
                }
            }
        }
    }
    let counts = word_counts
        .par_iter()
        .fold(HashMap::<String, u64>::new, |mut counts, (word, count)| {
            let mut random = Random(0x9E37_79B9 ^ word.len() as u64 ^ count << 8 | 1);
            for piece in split(&format!("\u{2581}{word}")) {
                *counts.entry(piece).or_default() += 10 * count;
            }
            // Misspelt words split into other pieces.
            for _ in 0..3 {
                let mut letters: Vec<char> = word.to_lowercase().chars().map(fold_char).collect();
                if letters.len() > 2 {
                    slip(&mut letters, &mut random);
                }
                for piece in split(&format!("\u{2581}{}", letters.iter().collect::<String>())) {
                    *counts.entry(piece).or_default() += count;
                }
            }
            counts
        })
        .reduce(HashMap::new, |mut a, b| {
            b.into_iter().for_each(|(piece, count)| *a.entry(piece).or_default() += count);
            a
        });
    let mut kept: Vec<(usize, &(String, f32), u64)> = all
        .iter()
        .enumerate()
        .filter_map(|(i, piece)| {
            let is_letter = piece.0.chars().count() == 1;
            let marks = piece.0.chars().next().and_then(|c| mark_counts.get(&c)).copied().unwrap_or(0);
            let count = counts.get(&piece.0).copied().unwrap_or(0) + if is_letter { marks } else { 0 };
            (count > 0).then_some((i, piece, if is_letter && count >= 20 { u64::MAX } else { count }))
        })
        .collect();
    kept.sort_by_key(|k| std::cmp::Reverse(k.2));
    kept.truncate(SUBWORDS - 3);
    let find = |name: &str| all.iter().position(|(piece, _)| piece == name).unwrap();
    let mut out = String::new();
    for name in ["<s>", "</s>", "<unk>"] {
        out += &format!("{}\t{name}\t-99\n", find(name));
    }
    for (i, (piece, score), _) in &kept {
        out += &format!("{i}\t{piece}\t{score}\n");
    }
    fs::write(format!("{tagger}/subwords.txt"), out).unwrap();

    let mut frequent: Vec<(String, u64)> = pairs.into_iter().collect();
    frequent.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let confused = CONFUSED
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split('\t').next())
        .filter(|w| w.contains(' '))
        .map(str::to_owned);
    // "to day" typed as "today" is no mistake.
    let phrases = frequent.into_iter().map(|(p, _)| p).filter(|p| !recognised.contains(&p.replace(' ', "")));
    for phrase in confused.chain(phrases.take(PHRASES)) {
        if seen.insert(phrase.clone()) {
            words.push(phrase);
        }
    }
    fs::write(format!("{tagger}/words.txt"), words.join("\n")).unwrap();
    let accents = [("esta", "está")];
    let mut inserts = vec![""];
    for word in small_words() {
        let word = accents.iter().find(|(plain, _)| *plain == word).map_or(word, |(_, accented)| accented);
        if !inserts.contains(&word) {
            inserts.push(word);
        }
    }
    fs::write(format!("{tagger}/inserts.txt"), inserts.join("\n")).unwrap();
    println!("{} subwords, {} words, {} small words", kept.len() + 3, words.len(), inserts.len());
}

impl Vocabulary {
    fn load(tagger: &str) -> Self {
        let subwords = read(format!("{tagger}/subwords.txt"));
        let subwords = Subwords::new(subwords.lines().map(|line| {
            let mut parts = line.split('\t').skip(1);
            (parts.next().unwrap().to_owned(), parts.next().unwrap().parse().unwrap())
        }));
        let words: HashMap<String, u32> = read(format!("{tagger}/words.txt"))
            .lines()
            .enumerate()
            .map(|(i, w)| (w.to_owned(), i as u32 + FIRST_WORD))
            .collect();
        let inserts = read(format!("{tagger}/inserts.txt"));
        let inserts = inserts.split('\n').enumerate().skip(1).map(|(i, w)| (w.to_owned(), i as u8)).collect();

        let models = models();
        let mut siblings: HashMap<String, Vec<String>> = HashMap::new();
        for (model, endings) in models.iter().zip(ENDINGS) {
            let is_common = |w: &str| model.find(w).is_some_and(|i| model.is_candidate(i) && model.unigram(i) > -14.0);
            for word in (SPECIAL.len() as u32..model.word_count() as u32)
                .map(|i| model.word(i))
                .filter(|w| words.contains_key(*w))
            {
                for group in endings {
                    for ending in group.split('|') {
                        let Some(stem) = word.strip_suffix(ending).filter(|s| s.chars().count() >= 3) else { continue };
                        for other in group.split('|').filter(|other| *other != ending) {
                            let sibling = format!("{stem}{other}");
                            if is_common(&sibling) {
                                siblings.entry(word.to_owned()).or_default().push(sibling);
                            }
                        }
                    }
                }
            }
        }
        let mut accented: HashMap<String, Vec<String>> = HashMap::new();
        for word in words.keys().filter(|w| !w.contains(' ')) {
            accented.entry(fold(word).replace('\'', "")).or_default().push(word.clone());
        }
        let mut relatives: HashMap<String, Vec<String>> = HashMap::new();
        for family in families() {
            for meant in &family {
                for word in accented.get(*meant).into_iter().flatten() {
                    let others = family.iter().filter(|other| *other != meant).map(ToString::to_string);
                    relatives.entry(word.clone()).or_default().extend(others);
                }
            }
        }
        let mut confused: HashMap<String, Vec<String>> = HashMap::new();
        for line in CONFUSED.lines().filter(|line| !line.starts_with('#')) {
            let mut parts = line.split('\t').map(str::to_owned);
            confused.entry(parts.next().unwrap()).or_default().extend(parts);
        }
        let phrases = words.keys().filter(|w| w.contains(' ')).cloned().collect();
        Self { subwords, words, inserts, siblings, relatives, confused, recognised: recognised(), phrases }
    }
}

/// One slip of the fingers.
fn slip(word: &mut Vec<char>, random: &mut Random) {
    const ROWS: [&str; 3] = ["qwertyuiop", "asdfghjkl", "zxcvbnm"];
    let neighbour = |c: char, random: &mut Random| {
        let place = ROWS.iter().enumerate().find_map(|(r, row)| row.find(fold_char(c)).map(|i| (r, i)));
        let Some((row, i)) = place else { return c };
        let near = |row: usize, i: usize| ROWS.get(row).and_then(|r| r.as_bytes().get(i)).map(|b| *b as char);
        let options: Vec<char> =
            [near(row, i.wrapping_sub(1)), near(row, i + 1), near(row.wrapping_sub(1), i), near(row + 1, i)]
                .into_iter()
                .flatten()
                .collect();
        *random.pick(&options)
    };
    let i = random.next(word.len());
    match random.next(100) {
        0..32 if i + 1 < word.len() => word.swap(i, i + 1),
        32..57 => {
            word.remove(i);
        }
        57..75 => word[i] = neighbour(word[i], random),
        75..87 => word.insert(i, word[i]),
        _ => {
            let c = neighbour(word[i], random);
            word.insert(i, c);
        }
    }
}

/// Spelling by ear.
fn misspell(word: &str, is_spanish: bool, random: &mut Random) -> Option<String> {
    const SPANISH: [(&str, &str); 22] = [
        ("b", "v"),
        ("v", "b"),
        ("ll", "y"),
        ("y", "ll"),
        ("ge", "je"),
        ("gi", "ji"),
        ("je", "ge"),
        ("ce", "se"),
        ("ci", "si"),
        ("z", "s"),
        ("s", "z"),
        ("h", ""),
        ("c", "s"),
        ("x", "s"),
        ("cc", "c"),
        ("qu", "k"),
        ("mb", "nb"),
        ("mp", "np"),
        ("rr", "r"),
        ("gü", "gu"),
        ("ñ", "n"),
        ("ea", "ia"),
    ];
    const ENGLISH: [(&str, &str); 22] = [
        ("ei", "ie"),
        ("ie", "ei"),
        ("ll", "l"),
        ("ss", "s"),
        ("mm", "m"),
        ("cc", "c"),
        ("tt", "t"),
        ("rr", "r"),
        ("l", "ll"),
        ("ance", "ence"),
        ("ence", "ance"),
        ("able", "ible"),
        ("ible", "able"),
        ("ph", "f"),
        ("wh", "w"),
        ("ely", "ly"),
        ("ate", "ite"),
        ("er", "or"),
        ("or", "er"),
        ("sc", "s"),
        ("ea", "ee"),
        ("ou", "o"),
    ];
    let options: Vec<&(&str, &str)> =
        if is_spanish { &SPANISH } else { &ENGLISH }.iter().filter(|(from, _)| word.contains(from)).collect();
    if options.is_empty() {
        // Verbs starting with a vowel sometimes get an h.
        return (is_spanish && word.starts_with(['a', 'e', 'i', 'o'])).then(|| format!("h{word}"));
    }
    let (from, to) = random.pick(&options);
    let result = word.replacen(from, to, 1);
    (result.chars().count() >= 2).then_some(result)
}

/// How this text was typed.
struct Style {
    lowers_starts: bool,
    lowers_all: bool,
    drops_accents: f64,
    drops_apostrophes: bool,
    drops_opening: f64,
    drops_commas: f64,
    drops_ends: f64,
    typos: f64,
    grammar: f64,
    confusions: f64,
    spaces: f64,
}

impl Style {
    fn new(random: &mut Random) -> Self {
        if random.chance(0.28) {
            return Self {
                lowers_starts: false,
                lowers_all: false,
                drops_accents: 0.0,
                drops_apostrophes: false,
                drops_opening: 0.0,
                drops_commas: 0.0,
                drops_ends: 0.0,
                typos: 0.0,
                grammar: 0.0,
                confusions: 0.0,
                spaces: 0.0,
            };
        }
        let lowers_starts = random.chance(0.6);
        Self {
            lowers_starts,
            lowers_all: lowers_starts && random.chance(0.7),
            drops_accents: *random.pick(&[0.0, 0.0, 0.0, 0.3, 0.6, 1.0, 1.0, 1.0, 1.0]),
            drops_apostrophes: random.chance(0.4),
            drops_opening: *random.pick(&[0.0, 0.0, 1.0, 1.0, 1.0]),
            drops_commas: *random.pick(&[0.0, 0.0, 0.3, 0.7, 1.0]),
            drops_ends: *random.pick(&[0.0, 0.0, 0.4, 0.8, 1.0]),
            typos: *random.pick(&[0.0, 0.0, 0.02, 0.05, 0.1, 0.25]),
            grammar: *random.pick(&[0.0, 0.0, 0.04, 0.08, 0.15, 0.25]),
            confusions: *random.pick(&[0.0, 0.2, 0.5]),
            spaces: *random.pick(&[0.0, 0.0, 0.01, 0.04, 0.1]),
        }
    }
}

struct Typed {
    text: String,
    /// In lower case. `None` if it goes away.
    meant: Option<String>,
    case: u8,
    closing: u8,
    opening: u8,
    insert: u8,
    /// What lies between this word and the one before.
    gap: String,
    is_fixed: bool,
}

struct Example {
    input: Input,
    labels: Vec<(u32, u8, u8, u8, u8)>,
    text: String,
}

fn make(clean: &str, language: usize, v: &Vocabulary, random: &mut Random) -> Option<Example> {
    let characters: Vec<char> = clean.chars().collect();
    let ranges = Input::word_ranges(&characters);
    if ranges.is_empty() || ranges.len() > MAX_WORDS {
        return None;
    }
    let style = Style::new(random);
    let is_spanish = language == 1;
    let is_dirty = style.typos + style.grammar + style.confusions + style.drops_accents > 0.0;
    let gap = |i: usize| -> String {
        let start = if i == 0 { 0 } else { ranges[i - 1].end };
        let end = ranges.get(i).map_or(characters.len(), |r| r.start);
        characters[start..end].iter().collect()
    };
    let other_closing = CLOSING.len() as u8 - 1;
    let mut out: Vec<Typed> = Vec::new();
    let mut insert = 0;
    let mut i = 0;
    // The gap before the word at `i`, and its marks.
    let (_, mut opening) = tagger::marks(&gap(0));
    let mut before = gap(0);
    if opening == 0 && !before.trim().is_empty() {
        opening = OPENING.len() as u8 - 1;
    }
    while i < ranges.len() {
        let original: String = characters[ranges[i].clone()].iter().collect();
        let after = gap(i + 1);
        let (closing, next_opening) = tagger::marks(&after);
        let lower = original.to_lowercase();
        let capitals = original.chars().filter(|c| c.is_uppercase()).count();
        let starts_big = original.chars().next().is_some_and(char::is_uppercase);
        let case = match capitals {
            0 => LOWER,
            1 if starts_big => CAPITAL,
            _ => OTHER_CASE,
        };
        let is_known = v.words.contains_key(&lower) && case != OTHER_CASE;
        let starts_sentence = i == 0
            || opening == 1
            || opening == 2
            || out.last().is_some_and(|w: &Typed| [2, 3, 4].contains(&w.closing));
        let mut word = Typed {
            text: lower.clone(),
            meant: Some(lower.clone()),
            case,
            closing,
            opening,
            insert,
            gap: before.clone(),
            is_fixed: !is_known,
        };
        insert = 0;

        // A small word left out. The next word is told.
        if let Some(&small) = v.inserts.get(&lower)
            && case == LOWER
            && closing == 0
            && next_opening == 0
            && word.opening == 0
            && word.insert == 0
            && !out.is_empty()
            && i + 1 < ranges.len()
            && random.chance(style.grammar * 0.2)
        {
            insert = small;
            i += 1;
            continue;
        }

        let mut consumed = 1;
        if is_known {
            // Two words typed as one.
            if closing == 0 && next_opening == 0 && i + 1 < ranges.len() && after == " " {
                let next: String = characters[ranges[i + 1].clone()].iter().collect();
                let phrase = format!("{lower} {next}");
                if v.phrases.contains(&phrase) {
                    let confused = v.confused.get(&phrase);
                    let joined = if let Some(confused) = confused
                        && random.chance(style.confusions * 0.5)
                    {
                        Some(random.pick(confused).clone())
                    } else if random.chance(style.spaces) {
                        Some(phrase.replace(' ', ""))
                    } else {
                        None
                    };
                    if let Some(joined) = joined {
                        consumed = 2;
                        word.text = joined;
                        word.meant = Some(phrase);
                        let (after_both, _) = tagger::marks(&gap(i + 2));
                        word.closing = after_both;
                    }
                }
            }
            if consumed == 1 {
                if let Some(confused) = v.confused.get(&lower)
                    && random.chance(style.confusions * 0.35)
                {
                    word.text = random.pick(confused).clone();
                } else if let Some(siblings) = v.siblings.get(&lower)
                    // The article is wrong far more often than the noun, so "un casa" means "una casa".
                    && random.chance(style.grammar * if ARTICLES.contains(&lower.as_str()) { 2.5 } else { 1.0 })
                {
                    word.text = random.pick(siblings).clone();
                } else if let Some(relatives) = v.relatives.get(&lower)
                    && random.chance(style.grammar * 0.3)
                {
                    word.text = random.pick(relatives).clone();
                }
            }
            if style.drops_accents > 0.0 && random.chance(style.drops_accents) {
                // People who leave out accents still have a key for ñ, mostly.
                let keeps_tilde = random.chance(0.6);
                word.text = word.text.chars().map(|c| if c == 'ñ' && keeps_tilde { c } else { fold_char(c) }).collect();
            } else if is_spanish && is_dirty && random.chance(0.004) {
                // A wrong accent.
                let mut letters: Vec<char> = word.text.chars().collect();
                if let Some(c) = letters.last_mut() {
                    *c = match *c {
                        'a' => 'á',
                        'e' => 'é',
                        'o' => 'ó',
                        c => c,
                    };
                }
                word.text = letters.into_iter().collect();
            }
            if style.drops_apostrophes && random.chance(0.85) {
                word.text = word.text.replace('\'', "");
            }
            if word.text.chars().count() >= 2 && random.chance(style.typos) {
                if random.chance(0.25) {
                    word.text = misspell(&word.text, is_spanish, random).unwrap_or(word.text);
                } else {
                    let mut letters: Vec<char> = word.text.chars().collect();
                    slip(&mut letters, random);
                    if letters.len() >= 6 && random.chance(0.15) {
                        slip(&mut letters, random);
                    }
                    word.text = letters.into_iter().filter(|c| c.is_alphabetic() || *c == '\'').collect();
                    word.text = word.text.trim_matches('\'').to_owned();
                }
            }
            if word.text.is_empty() {
                return None;
            }
            // Slang and loans, which stay.
            if consumed == 1 && word.text == lower && case == LOWER {
                let slang = match lower.as_str() {
                    "que" if random.chance(0.02) => Some("q"),
                    "también" if random.chance(0.1) => Some("tb"),
                    "porque" if random.chance(0.05) => Some("pq"),
                    "you" if random.chance(0.015) => Some("u"),
                    "tomorrow" if random.chance(0.1) => Some("tmrw"),
                    "thanks" if random.chance(0.1) => Some("thx"),
                    _ if is_spanish
                        && out.last().is_some_and(|w| ["el", "un", "los", "del", "al"].contains(&w.text.as_str()))
                        && random.chance(0.03) =>
                    {
                        Some(*random.pick(LOANS))
                    }
                    _ => None,
                };
                if let Some(slang) = slang {
                    word.text = slang.into();
                    word.meant = Some(slang.into());
                    word.is_fixed = true;
                }
            }
        } else {
            word.text = original.clone();
        }

        // Capitals.
        if is_known || (case == CAPITAL && !word.is_fixed) {
            let lowers = case == CAPITAL && ((starts_sentence && style.lowers_starts) || style.lowers_all);
            if case == CAPITAL && !lowers || (case == LOWER && is_dirty && random.chance(0.002)) {
                word.text = capitalise(&word.text);
            }
        } else if case == CAPITAL && style.lowers_all {
            word.text = original.to_lowercase();
        }

        let last = i + consumed - 1;
        let after = gap(last + 1);
        let (_, next_opening) = tagger::marks(&after);
        // One word typed as two.
        let letters: Vec<char> = word.text.chars().collect();
        let halves =
            (consumed == 1 && is_known && !word.is_fixed && letters.len() >= 4 && random.chance(style.spaces * 0.2))
                .then(|| 1 + random.next(letters.len() - 1));
        // "more better" and "please to check".
        let doubled = match lower.as_str() {
            "better" | "worse" | "easier" | "bigger" | "faster" | "cheaper" | "older" | "stronger" | "smaller" => {
                "more"
            }
            "best" | "worst" | "easiest" | "biggest" => "most",
            "mejor" | "peor" | "mayor" | "menor" => "más",
            _ if out.last().is_some_and(|w| w.text == "please") => "to",
            _ => "",
        };
        if !doubled.is_empty()
            && word.opening == 0
            && word.insert == 0
            && !starts_sentence
            && case == LOWER
            && out.last().is_some_and(|w| w.text != doubled && w.text != "mas" && w.text != "much")
            && random.chance(style.grammar * 2.0)
        {
            out.push(Typed {
                text: if style.drops_accents > 0.0 { doubled.replace('á', "a") } else { doubled.to_owned() },
                meant: None,
                case: LOWER,
                closing: 0,
                opening: 0,
                insert: 0,
                gap: std::mem::replace(&mut word.gap, " ".into()),
                is_fixed: true,
            });
        } else if is_dirty
            && !out.is_empty()
            && word.opening == 0
            && word.insert == 0
            && !starts_sentence
            && random.chance(style.grammar * 0.05)
        {
            // A small word too many.
            let extra = if random.chance(0.3) { lower.clone() } else { (*random.pick(SPURIOUS[language])).to_owned() };
            if v.words.contains_key(&extra) && extra.chars().count() <= 4 && extra != lower {
                out.push(Typed {
                    text: extra,
                    meant: None,
                    case: LOWER,
                    closing: 0,
                    opening: 0,
                    insert: 0,
                    gap: std::mem::replace(&mut word.gap, " ".into()),
                    is_fixed: true,
                });
            }
        }
        if let Some(at) = halves {
            let right: String = letters[at..].iter().collect();
            let closing = std::mem::take(&mut word.closing);
            word.text = letters[..at].iter().collect();
            word.is_fixed = true;
            out.push(word);
            out.push(Typed {
                text: right,
                meant: None,
                case: LOWER,
                closing,
                opening: 0,
                insert: 0,
                gap: " ".into(),
                is_fixed: true,
            });
        } else {
            out.push(word);
        }

        // The marks after it.
        let closing = out.last().unwrap().closing;
        let is_end = [2, 3, 4].contains(&closing);
        let mut typed_marks =
            if closing == other_closing { String::new() } else { CLOSING[closing as usize].to_owned() };
        if is_end && random.chance(style.drops_ends) {
            typed_marks = if random.chance(0.35) && last + 1 < ranges.len() { ",".into() } else { String::new() };
        } else if closing == 1 && random.chance(style.drops_commas) {
            typed_marks.clear();
        } else if closing == 0 && is_dirty && after == " " && random.chance(0.006) {
            typed_marks = ",".into();
        }
        let typed_opening = if next_opening as usize == OPENING.len() - 1 || random.chance(style.drops_opening) {
            ""
        } else {
            OPENING[next_opening as usize]
        };
        before = if closing == other_closing || next_opening as usize == OPENING.len() - 1 {
            after.clone()
        } else if last + 1 == ranges.len() {
            typed_marks
        } else if typed_marks.is_empty() {
            format!(" {typed_opening}")
        } else if is_dirty && random.chance(0.03) {
            format!(" {typed_marks}{typed_opening}")
        } else if is_dirty && typed_marks != "." && random.chance(0.04) {
            format!("{typed_marks}{typed_opening}")
        } else {
            format!("{typed_marks} {typed_opening}")
        };
        opening = next_opening;
        i += consumed;

        if is_end && i < ranges.len() && opening == 0 && random.chance(0.03) {
            // Slang between two sentences, without marks.
            let slang = *random.pick(SLANG[language]);
            out.push(Typed {
                text: slang.into(),
                meant: Some(slang.into()),
                case: OTHER_CASE,
                closing: 0,
                opening: 0,
                insert: 0,
                gap: std::mem::replace(&mut before, " ".into()),
                is_fixed: true,
            });
        }
    }

    // The space bar, one letter early or late.
    for i in 1..out.len() {
        if out[i].gap != " " || !random.chance(style.spaces) {
            continue;
        }
        let can = |w: &Typed| {
            w.meant.is_some() && !w.is_fixed && w.text.chars().count() >= 2 && w.text.chars().all(char::is_lowercase)
        };
        if !can(&out[i - 1]) || !can(&out[i]) {
            continue;
        }
        if random.chance(0.5) {
            let c = out[i - 1].text.pop().unwrap();
            out[i].text.insert(0, c);
        } else {
            let c = out[i].text.remove(0);
            out[i - 1].text.push(c);
        }
    }

    let mut text = String::new();
    for word in &out {
        text += &word.gap;
        text += &word.text;
    }
    text += &before;
    let characters: Vec<char> = text.chars().collect();
    let input = Input::new(&characters, &v.subwords);
    let is_aligned = input.words.len() == out.len()
        && input
            .words
            .iter()
            .zip(&out)
            .all(|(range, word)| characters[range.clone()].iter().copied().eq(word.text.chars()));
    if !is_aligned || input.subwords.len() > 320 {
        return None;
    }
    let mut labels = Vec::with_capacity(out.len());
    for word in &out {
        let target = match &word.meant {
            None => DELETE,
            Some(meant) if *meant == word.text.to_lowercase() => KEEP,
            Some(meant) => *v.words.get(meant)?,
        };
        labels.push((target, word.case, word.closing, word.opening, word.insert));
    }
    Some(Example { input, labels, text })
}

fn capitalise(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect()
}

fn examples(corpora: &[Corpus; 2], v: &Vocabulary, seed: u64, count: usize) -> Vec<Example> {
    (0..count.div_ceil(1000))
        .into_par_iter()
        .flat_map_iter(|block| {
            let mut random = Random((seed + block as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            for _ in 0..8 {
                random.next(2);
            }
            let mut made = Vec::with_capacity(1000);
            while made.len() < 1000 {
                let language = random.next(2);
                let text = corpora[language].text(&mut random);
                made.extend(make(&text, language, v, &mut random));
            }
            made
        })
        .collect()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (dir, tagger) = (&args[2], &args[3]);
    if args[1] == "vocabulary" {
        return choose_vocabulary(dir, tagger);
    }
    let count: usize = args[4].parse().unwrap();
    let name = args.get(5).map_or("show", String::as_str);
    let v = Vocabulary::load(tagger);
    let is_dev = name == "dev";
    let corpora = ["en", "es"].map(|language| corpus(dir, tagger, language, &v.recognised, is_dev));
    for corpus in &corpora {
        eprintln!(
            "{} single, {} dialogue, {} articles",
            corpus.single.len(),
            corpus.dialogue.iter().filter(|l| !l.is_empty()).count(),
            corpus.articles.len()
        );
    }
    let words: Vec<&String> = {
        let mut words: Vec<_> = v.words.iter().collect();
        words.sort_by_key(|(_, id)| **id);
        words.into_iter().map(|(word, _)| word).collect()
    };
    if name == "show" {
        for example in examples(&corpora, &v, 7, count).iter().take(count) {
            println!("{}", example.text);
            let mut shown = String::new();
            for (range, (word, case, closing, opening, insert)) in example.input.words.iter().zip(&example.labels) {
                let typed: String = example.text.chars().skip(range.start).take(range.len()).collect();
                let insert =
                    v.inserts.iter().find(|(_, id)| *id == insert).map_or(String::new(), |(w, _)| format!("+{w} "));
                let word = match *word {
                    KEEP => typed,
                    DELETE => "×".into(),
                    id => format!("[{}]", words[(id - FIRST_WORD) as usize]),
                };
                let word = if *case == CAPITAL { format!("^{word}") } else { word };
                shown += &format!("{}{insert}{word}{} ", OPENING[*opening as usize], CLOSING[*closing as usize]);
            }
            println!("  {shown}\n");
        }
        return;
    }

    let folder = format!("{tagger}/{name}");
    fs::create_dir_all(&folder).unwrap();
    let mut files: Vec<BufWriter<fs::File>> = ["subwords", "counts", "ends", "words", "marks"]
        .iter()
        .map(|part| BufWriter::new(fs::File::create(format!("{folder}/{part}.bin")).unwrap()))
        .collect();
    let mut done = 0;
    while done < count {
        let part = (count - done).min(400_000);
        for example in examples(&corpora, &v, 1_000_000 * (1 + u64::from(is_dev)) + done as u64, part) {
            let Example { input, labels, .. } = example;
            for id in &input.subwords {
                files[0].write_all(&id.to_le_bytes()).unwrap();
            }
            for size in [input.subwords.len() as u16, labels.len() as u16] {
                files[1].write_all(&size.to_le_bytes()).unwrap();
            }
            for (first, last) in &input.ends {
                files[2].write_all(&first.to_le_bytes()).unwrap();
                files[2].write_all(&last.to_le_bytes()).unwrap();
            }
            for (word, case, closing, opening, insert) in &labels {
                files[3].write_all(&word.to_le_bytes()).unwrap();
                files[4].write_all(&[*case, *closing, *opening, *insert]).unwrap();
            }
        }
        done += part;
        eprintln!("{done}");
    }
}
