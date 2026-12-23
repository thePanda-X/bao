//! `tagger <model file> [raw]` reads lines of text and prints them corrected, with the time on stderr. With "raw" it
//! prints the network's own numbers, to compare them with the trainer's. With "alone" the quick engine does not help.
use corrector_core::tagger::{Input, MARGINS, Margins, Network};
use corrector_core::{Key, Proposal, Session};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let started = std::time::Instant::now();
    let network = Network::new(std::fs::read(&args[1]).expect("a model file").leak());
    eprintln!("loaded in {:?}", started.elapsed());
    let alone = args.last().is_some_and(|arg| arg == "alone");
    let mode = args.get(2).map_or("", String::as_str);
    let margins = match mode.split_once('=') {
        Some(("margins", list)) => {
            let m: Vec<f32> = list.split(',').map(|m| m.parse().expect("a number")).collect();
            let [change, accent, accented, word, delete, insert, case, add_mark, change_mark] = m[..] else {
                panic!("nine margins")
            };
            Margins { change, accent, accented, word, delete, insert, case, add_mark, change_mark }
        }
        _ => MARGINS,
    };
    let mut session = Session::new();
    let mut times = Vec::new();
    for line in std::io::stdin().lines().map(Result::unwrap) {
        if mode == "raw" {
            let input = Input::new(&line.chars().collect::<Vec<_>>(), &network.subwords);
            println!("{:?} {:?}", input.subwords, input.ends);
            for answer in network.answers(&input, &|| true).unwrap() {
                println!(
                    "{:?} {:?} {:?} {:?}",
                    answer.action,
                    answer.case,
                    answer.closing,
                    network.choices(&answer, 3)
                );
            }
            continue;
        }
        session.on_key(Key::Enter);
        session.on_key(Key::Char(line.chars().last().expect("text")));
        session.extend_back(&line, true);
        let fixes = if alone { None } else { session.review() };
        let draft = session.draft().expect("a draft");
        let text = fixes.as_ref().map_or_else(|| draft.text(), |fixes| draft.text_with(fixes));
        let started = std::time::Instant::now();
        let answer = network.correct(&text, &margins, &|| true).unwrap();
        times.push((started.elapsed(), line.len()));
        if mode == "answer" {
            println!("{answer}");
            continue;
        }
        let proposal = draft.compare(&answer).or(fixes);
        println!("{}", applied(&mut session, &line, proposal));
    }
    times.sort();
    if let (Some(median), Some(most)) = (times.get(times.len() / 2), times.last()) {
        eprintln!("median {:?}, slowest {:?} for {} bytes", median.0, most.0, most.1);
    }
}

fn applied(session: &mut Session, line: &str, proposal: Option<Proposal>) -> String {
    let Some(edit) = proposal.and_then(|proposal| session.accept(proposal)) else { return line.to_owned() };
    let kept = line.chars().count() - edit.backspaces;
    line.chars().take(kept).chain(edit.text.chars()).collect()
}
