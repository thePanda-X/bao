//! Reads lines of typed text, a tab and a model's answer. Prints what Corrector would make of each.
use corrector_core::{Edit, Key, Session};

fn main() {
    let mut session = Session::new();
    for line in std::io::stdin().lines().map(Result::unwrap) {
        let (typed, answer) = line.split_once('\t').expect("a tab");
        session.on_key(Key::Enter);
        // As if it was there before, so that nothing is fixed on the way.
        session.on_key(Key::Char(typed.chars().last().unwrap()));
        session.extend_back(typed, true);
        let mut text: Vec<char> = typed.chars().collect();
        let proposal = session.draft().and_then(|draft| draft.compare(answer));
        if let Some(Edit { backspaces, text: more, .. }) = proposal.and_then(|p| session.accept(p)) {
            text.truncate(text.len() - backspaces);
            text.extend(more.chars());
        }
        println!("{}", text.into_iter().collect::<String>());
    }
}
