//! Scores the whole core on held-out sentences typed with mistakes, key by key, with a pause at the end.
//! `corrector-eval <held-out dir> <tune|report> [margins: six numbers, word end then pause] [show]`

use std::fmt::Write;
use std::time::{Duration, Instant};

use corrector_core::text::{Item, fold_char, items};
use corrector_core::{Edit, Key, Margins, Session, TUNING, Tuning};
use rayon::prelude::*;

/// Small deterministic generator, so that every run sees the same typos.
struct Random(u64);

impl Random {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % below
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.next(100) < percent
    }
}

#[derive(Clone, Copy)]
struct Noise {
    slip_percent: usize,
    second_slip_percent: usize,
    drop_accents: bool,
    /// How often the space comes one letter early or late.
    space_percent: usize,
}

#[derive(Default, Clone)]
struct Score {
    words: usize,
    typos: usize,
    fixed: usize,
    wrong: usize,
    harmed: usize,
    skipped: usize,
    slowest_key: Duration,
    slowest_review: Duration,
    examples: Vec<String>,
    missed: Vec<String>,
}

const ROWS: [&str; 3] = ["qwertyuiop", "asdfghjkl", "zxcvbnm"];

fn neighbour(c: char, random: &mut Random) -> char {
    for row in ROWS {
        if let Some(i) = row.find(c) {
            let j = if i == 0 || (i + 1 < row.len() && random.chance(50)) { i + 1 } else { i - 1 };
            return row.as_bytes()[j] as char;
        }
    }
    c
}

fn slip(word: &mut Vec<char>, random: &mut Random) {
    let i = random.next(word.len());
    match random.next(100) {
        0..35 if i + 1 < word.len() => word.swap(i, i + 1),
        35..60 => {
            word.remove(i);
        }
        60..80 => word[i] = neighbour(word[i], random),
        _ => {
            let c = if random.chance(50) { word[i] } else { neighbour(word[i], random) };
            word.insert(i, c);
        }
    }
}

fn apply(field: &mut Vec<char>, edit: &Edit) {
    field.truncate(field.len() - edit.backspaces);
    field.extend(edit.text.chars());
}

fn pause(session: &mut Session, field: &mut Vec<char>, score: &mut Score) {
    let started = Instant::now();
    let proposal = session.review();
    score.slowest_review = score.slowest_review.max(started.elapsed());
    if let Some(edit) = proposal.and_then(|p| session.accept(p)) {
        apply(field, &edit)
    }
}

fn type_text(session: &mut Session, text: &str, score: &mut Score) -> String {
    session.on_key(Key::Enter);
    let mut field = Vec::new();
    for c in text.chars() {
        let started = Instant::now();
        let edit = session.on_key(Key::Char(c));
        score.slowest_key = score.slowest_key.max(started.elapsed());
        if let Some(edit) = &edit {
            apply(&mut field, edit)
        }
        if edit.is_none_or(|e| e.resend_key) {
            field.push(c)
        }
        if c == ' ' && field.len() > 1 && matches!(field[field.len() - 2], '.' | ',' | '?' | '!') {
            pause(session, &mut field, score)
        }
    }
    pause(session, &mut field, score);
    field.into_iter().collect()
}

fn run(lines: &[&str], noise: Noise, tuning: Tuning) -> Score {
    let chunk = lines.len().div_ceil(10).max(1);
    lines
        .par_chunks(chunk)
        .enumerate()
        .map(|(n, lines)| {
            let mut session = Session::with_tuning(tuning);
            let mut random = Random(0x9E37_79B9_7F4A_7C15 ^ (n as u64 + 1) << 32);
            let mut score = Score::default();
            for line in lines {
                let gold: Vec<String> = line.split(' ').map(str::to_owned).collect();
                let mut typed: Vec<String> = gold
                    .iter()
                    .map(|word| {
                        let mut letters: Vec<char> =
                            word.chars().map(|c| if noise.drop_accents { fold_char(c) } else { c }).collect();
                        if letters.len() >= 3
                            && letters.iter().all(|c| c.is_lowercase())
                            && random.chance(noise.slip_percent)
                        {
                            slip(&mut letters, &mut random);
                            if letters.len() >= 5 && random.chance(noise.second_slip_percent) {
                                slip(&mut letters, &mut random)
                            }
                        }
                        letters.into_iter().collect()
                    })
                    .collect();
                for i in 1..typed.len() {
                    let is_plain = |w: &str| w.chars().count() >= 2 && w.chars().all(char::is_alphabetic);
                    if random.chance(noise.space_percent) && is_plain(&typed[i - 1]) && is_plain(&typed[i]) {
                        if random.chance(50) {
                            let c = typed[i - 1].pop().unwrap();
                            typed[i].insert(0, c);
                        } else {
                            let c = typed[i].remove(0);
                            typed[i - 1].push(c);
                        }
                    }
                }
                let got = type_text(&mut session, &typed.join(" "), &mut score);
                let got: Vec<&str> = got.split(' ').collect();
                if got.len() != gold.len() {
                    score.skipped += 1;
                    score.harmed += 1;
                    continue;
                }
                for ((gold, typed), got) in gold.iter().zip(&typed).zip(got) {
                    score.words += 1;
                    let is_typo = gold != typed;
                    score.typos += usize::from(is_typo);
                    if got == gold {
                        score.fixed += usize::from(is_typo)
                    } else if got == typed {
                        score.missed.push(format!("{typed}({gold})"))
                    } else {
                        if is_typo {
                            score.wrong += 1
                        } else {
                            score.harmed += 1
                        }
                        score.examples.push(format!("{}{typed}>{got}({gold})", if is_typo { "" } else { "!" }));
                    }
                }
            }
            score
        })
        .reduce(Score::default, |mut a, b| {
            a.words += b.words;
            a.typos += b.typos;
            a.fixed += b.fixed;
            a.wrong += b.wrong;
            a.harmed += b.harmed;
            a.skipped += b.skipped;
            a.slowest_key = a.slowest_key.max(b.slowest_key);
            a.slowest_review = a.slowest_review.max(b.slowest_review);
            a.examples.extend(b.examples);
            a.missed.extend(b.missed);
            a
        })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let half = usize::from(args[2] == "report");
    let mut tuning = TUNING;
    if args.len() >= 9 {
        let n: Vec<f32> = args[3..9].iter().map(|a| a.parse().unwrap()).collect();
        let margins = |i: usize| Margins { not_a_word: n[i], accent: n[i + 1], other_word: n[i + 2] };
        tuning = Tuning { at_word_end: margins(0), at_pause: margins(3) };
    }
    let mut out = String::new();
    for language in ["en", "es"] {
        let read = |path: String| std::fs::read_to_string(path).unwrap();
        let text = read(format!("{}/heldout_{language}.txt", args[1]));
        // Subtitles have real typos and missing accents of their own, so only Tatoeba is used as the truth.
        let trusted = read(format!("{}/tatoeba/{language}.txt", args[1]));
        let trusted: std::collections::HashSet<&str> = trusted.lines().collect();
        let lines: Vec<&str> = text
            .lines()
            .skip(half)
            .step_by(2)
            .filter(|l| trusted.contains(l))
            .filter(|l| {
                let i = items(&l.chars().collect::<Vec<_>>());
                i.len() >= 4 && !i.iter().any(|i| matches!(i, Item::Opaque { .. }))
            })
            .collect();
        let plain = Noise { slip_percent: 0, second_slip_percent: 0, drop_accents: false, space_percent: 0 };
        let docs: &[&str] = if language == "en" { &["en_prose", "en_tech"] } else { &["es"] };
        for name in docs {
            let text = read(format!("{}/docs/{name}.txt", args[1])).replace('\r', "");
            let lines: Vec<String> = text
                .split("\n\n")
                .skip(half)
                .step_by(2)
                .map(|p| p.split_whitespace().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" "))
                .filter(|p| !p.is_empty())
                .collect();
            // Long paragraphs would outgrow what a session remembers, which a person never notices but this count would.
            let s = run(&lines.iter().map(String::as_str).collect::<Vec<_>>(), plain, tuning);
            writeln!(
                out,
                "{language} doc {name:<9} words {:>6} | changed {:.1} per 1000",
                s.words,
                1000.0 * s.harmed as f64 / s.words as f64
            )
            .unwrap();
            if args.last().is_some_and(|a| a == "show") {
                writeln!(out, "    {}", s.examples.iter().take(40).cloned().collect::<Vec<_>>().join("  ")).unwrap()
            }
        }
        let mut sets = vec![("clean", plain)];
        if language == "es" {
            sets.push(("no accents", Noise { drop_accents: true, ..plain }))
        }
        sets.push(("slips", Noise { slip_percent: 12, drop_accents: language == "es", ..plain }));
        sets.push((
            "jumbled",
            Noise { slip_percent: 50, second_slip_percent: 40, drop_accents: language == "es", ..plain },
        ));
        sets.push(("spaces", Noise { space_percent: 8, drop_accents: language == "es", ..plain }));
        sets.push(("both", Noise { slip_percent: 25, space_percent: 20, drop_accents: language == "es", ..plain }));
        for (name, noise) in sets {
            let s = run(&lines, noise, tuning);
            let percent = |n: usize| 100.0 * n as f64 / s.typos.max(1) as f64;
            writeln!(out, "{language} {name:<11} words {:>6} typos {:>5} | fixed {:5.1}% wrong {:4.1}% | good words harmed {:4.1} per 1000 | slowest key {:.0?} review {:.0?}",
                s.words, s.typos, percent(s.fixed), percent(s.wrong), 1000.0 * s.harmed as f64 / s.words as f64, s.slowest_key, s.slowest_review).unwrap();
            if args.last().is_some_and(|a| a == "show") {
                let every = (s.examples.len() / 28).max(1);
                let every_missed = (s.missed.len() / 40).max(1);
                writeln!(
                    out,
                    "    missed: {}",
                    s.missed.iter().step_by(every_missed).take(40).cloned().collect::<Vec<_>>().join("  ")
                )
                .unwrap();
                writeln!(
                    out,
                    "    {}",
                    s.examples.iter().step_by(every).take(28).cloned().collect::<Vec<_>>().join("  ")
                )
                .unwrap();
            }
        }
    }
    print!("{out}");
}
