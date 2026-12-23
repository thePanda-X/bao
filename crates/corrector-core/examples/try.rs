//! Types each argument into a session, pauses, and prints the result.
use corrector_core::{Edit, Key, Session};

fn apply(field: &mut String, edit: &Edit) {
    for _ in 0..edit.backspaces {
        field.pop();
    }
    field.push_str(&edit.text);
}

fn main() {
    let started = std::time::Instant::now();
    let mut session = Session::new();
    println!("loaded in {:?}", started.elapsed());
    for text in std::env::args().skip(1) {
        session.on_key(Key::Enter);
        let mut field = String::new();
        let mut slowest = std::time::Duration::ZERO;
        for c in text.chars() {
            let started = std::time::Instant::now();
            let edit = session.on_key(Key::Char(c));
            slowest = slowest.max(started.elapsed());
            if let Some(edit) = &edit {
                apply(&mut field, edit)
            }
            if edit.is_none_or(|e| e.resend_key) {
                field.push(c)
            }
        }
        println!("\ntyped  {text}\nwords  {field}");
        let started = std::time::Instant::now();
        let proposal = session.review();
        let review = started.elapsed();
        if let Some(edit) = proposal.and_then(|p| session.accept(p)) {
            apply(&mut field, &edit)
        }
        println!("pause  {field}\n       slowest key {slowest:?}, review {review:?}");
    }
}
