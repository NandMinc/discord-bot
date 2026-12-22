use rusqlite::Connection;

use super::store::{apply, obey, recall};
use super::*;

fn day(s: &str) -> NaiveDate {
    s.parse().unwrap()
}

fn today() -> NaiveDate {
    day("2026-03-02")
}

fn notes(texts: &[&str], first_id: i64) -> Vec<Note> {
    let texts = texts.iter().zip(first_id..);
    texts
        .map(|(text, id)| Note {
            id,
            text: (*text).to_owned(),
        })
        .collect()
}

fn new(text: &str) -> New {
    New {
        text: text.to_owned(),
        until: None,
    }
}

fn texts(notes: &[Note]) -> Vec<&str> {
    notes.iter().map(|n| n.text.as_str()).collect()
}

/// What an answer changes, with two facts and one server note already there.
fn change(question: &str, answer: &str) -> Change {
    split(question, answer, &some_memory(), today()).1
}

fn some_memory() -> Memory {
    Memory {
        person: notes(&["plays bass", "has a cat called Miso"], 10),
        server: notes(&["movie night is every Sunday"], 20),
        ..Memory::default()
    }
}

#[test]
fn hidden_lines_are_taken_out_of_the_answer() {
    let (text, change) = split(
        "I love climbing",
        "Up you go!\n- **REMEMBER: loves climbing**",
        &some_memory(),
        today(),
    );
    assert_eq!(text, "Up you go!");
    assert_eq!(change.person, [new("loves climbing")]);
    let (text, change) = split("hi", "Hello!\n\nI remember: nothing.", &some_memory(), today());
    assert_eq!(text, "Hello!\n\nI remember: nothing.");
    assert!(change.is_empty());
}

#[test]
fn music_lines_are_left_for_the_music() {
    let (text, _) = split("play numb", "Sure!\nPLAY: numb", &some_memory(), today());
    assert_eq!(text, "Sure!\nPLAY: numb");
}

#[test]
fn notes_come_only_from_what_the_person_just_said() {
    // In the recent chat, but not in the question: that would be eavesdropping.
    assert!(change("hi there", "Hi!\nREMEMBER: is moving to Calgary").is_empty());
    assert!(change("what's up with you", "Hi!\nSERVER: the raid is with you on Friday").is_empty());
    assert_eq!(change("I'm playing drums now", "REMEMBER: plays drums").person.len(), 1);
    assert_eq!(change("call me Al", "REMEMBER: likes to be called Al").person.len(), 1);
}

#[test]
fn contact_details_are_never_kept() {
    for (question, note) in [
        ("my number is 604 555 0123", "number is 604 555 0123"),
        ("mail me at a@b.ca", "mail is a@b.ca"),
        ("my site is www.example.com", "site is www.example.com"),
        ("my page http://a.b", "page is http://a.b"),
    ] {
        assert!(change(question, &format!("REMEMBER: {note}")).is_empty(), "{note}");
    }
}

#[test]
fn sensitive_things_are_never_kept() {
    for (question, note) in [
        ("I got diagnosed with ADHD", "has ADHD"),
        ("my girlfriend and I love hiking", "loves hiking"),
        ("starting new meds, love tea", "loves tea"),
    ] {
        assert!(change(question, &format!("REMEMBER: {note}")).is_empty(), "{note}");
        assert!(change(question, &format!("SERVER: {note}")).is_empty(), "{note}");
    }
    assert_eq!(
        change("I love transit maps", "REMEMBER: loves transit maps")
            .person
            .len(),
        1
    );
}

#[test]
fn long_and_repeated_and_many_notes_are_refused() {
    let long = format!("bass {}", "x".repeat(MAX_CHARS));
    assert!(change("bass", &format!("REMEMBER: {long}")).is_empty());
    assert!(change("I play bass", "REMEMBER: Plays bass").is_empty());
    let many = "REMEMBER: tea a\nREMEMBER: tea b\nREMEMBER: tea c";
    assert_eq!(change("tea", many).person.len(), MAX_NEW);
}

#[test]
fn a_note_can_have_a_last_day() {
    let exam = |until: &str| change("exam on friday", &format!("REMEMBER: has an exam | until {until}")).person;
    assert_eq!(exam("2026-03-06")[0].until, Some(day("2026-03-06")));
    assert_eq!(exam("2026-03-02").len(), 1, "today still counts");
    assert!(exam("2026-03-01").is_empty());
    assert_eq!(exam("friday")[0], new("has an exam"));
}

#[test]
fn forgetting_goes_by_number() {
    assert_eq!(change("forget that I play bass", "Gone!\nFORGET: 1").forget, [10]);
    assert_eq!(change("please forget movie night", "FORGET: S1").forget, [20]);
    assert_eq!(change("forget those", "FORGET: 1, 2, 7, 0, S9, x").forget, [10, 11]);
}

#[test]
fn forgetting_saves_nothing() {
    let change = change("forget that I play bass", "FORGET: 1\nREMEMBER: used to play bass");
    assert!(change.person.is_empty() && change.forget == [10]);
}

#[test]
fn nothing_is_forgotten_unless_asked_or_replaced() {
    assert!(change("I forgot my keys", "FORGET: 1").is_empty());
    assert!(change("forget it, what's for lunch", "FORGET: 1").is_empty());
    let switched = change("I switched to drums", "FORGET: 1, 2\nREMEMBER: plays drums");
    assert_eq!((switched.forget, switched.person.len()), (vec![10], 1));
}

#[test]
fn she_doesnt_claim_to_forget_what_she_kept() {
    let missed = |q: &str, a: &str| missed_forgetting(q, &some_memory(), &change(q, a));
    assert!(missed("forget that", "Gone!"));
    assert!(!missed("forget that", "Gone!\nFORGET: 1"));
    assert!(!missed("forget it", "Fine!"));
    assert!(!missed_forgetting(
        "forget that",
        &Memory::default(),
        &Change::default()
    ));
}

#[test]
fn someone_who_opted_out_changes_nothing() {
    let memory = Memory {
        off: true,
        ..some_memory()
    };
    let answer = "REMEMBER: loves tea\nSERVER: tea time daily\nFORGET: S1";
    assert!(split("tea", answer, &memory, today()).1.is_empty());
    assert!(!with_memory("q", &memory, "Sam", today()).contains("bass"));
}

#[test]
fn orders_are_whole_messages() {
    for text in [
        "Forget everything about me!",
        "please forget me",
        "can you forget everything pls?",
    ] {
        assert_eq!(order(text), Some(Order::ForgetAll), "{text}");
    }
    for text in [
        "Don't remember me",
        "don’t remember me please",
        "hutao, stop remembering me",
    ] {
        assert_eq!(order(text), Some(Order::Stop), "{text}");
    }
    assert_eq!(order("You can remember me again"), Some(Order::Start));
    assert_eq!(order("ok you can remember me"), Some(Order::Start));
    for text in [
        "remember me?",
        "can you remember me?",
        "forget everything I said about the raid",
        "forget that",
        "",
        "please",
    ] {
        assert_eq!(order(text), None, "{text}");
    }
    // The way back that Stop's reply suggests has to work.
    assert!(Order::Stop.reply().contains("you can remember me"));
}

#[test]
fn the_ai_sees_numbered_notes_before_the_question() {
    let known = Known {
        first: day("2026-01-05"),
        last: day("2026-03-01"),
        days: 12,
    };
    let memory = Memory {
        known: Some(known),
        ..some_memory()
    };
    let text = with_memory("Sam says to you: hi", &memory, "Sam", today());
    assert!(text.contains("Today is Monday 2026-03-02."));
    assert!(text.contains("regular chat buddies, first on 2026-01-05, last yesterday"));
    assert!(text.contains("\n1. plays bass\n2. has a cat called Miso\n"));
    assert!(text.contains("\nS1. movie night is every Sunday\n"));
    assert!(text.find("S1.") < text.find("Sam says to you: hi") && text.ends_with(REMINDER));
    // Everyone is new to a new memory: no "nice to meet you" to old friends.
    let text = with_memory("q", &Memory::default(), "Sam", today());
    assert!(text.contains("don't say it's nice to meet them"));
}

// --- The database ---

const SAM: u64 = 1;
const MATT: u64 = 2;

fn db() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(MIGRATION).unwrap();
    conn
}

fn save(conn: &mut Connection, guild: u64, user: u64, note: &str) {
    let change = Change {
        person: vec![new(note)],
        ..Change::default()
    };
    apply(conn, guild, user, &change).unwrap();
}

#[test]
fn familiarity_grows_by_the_day() {
    let mut conn = db();
    assert_eq!(recall(&mut conn, 9, SAM, today()).unwrap().known, None);
    recall(&mut conn, 9, SAM, today()).unwrap();
    let later = day("2026-03-05");
    let known = recall(&mut conn, 9, SAM, later).unwrap().known.unwrap();
    assert_eq!((known.first, known.last, known.days), (today(), today(), 1));
    let known = recall(&mut conn, 9, SAM, later).unwrap().known.unwrap();
    assert_eq!((known.last, known.days), (later, 2));
    // Old days stop counting, but she still knows them.
    let known = recall(&mut conn, 9, SAM, day("2026-06-01")).unwrap().known.unwrap();
    assert_eq!((known.first, known.last, known.days), (today(), later, 0));
}

#[test]
fn notes_stay_with_their_person_and_server() {
    let mut conn = db();
    recall(&mut conn, 9, SAM, today()).unwrap();
    save(&mut conn, 9, SAM, "plays bass");
    let shared = Change {
        server: vec![new("movie night is every Sunday")],
        ..Change::default()
    };
    apply(&mut conn, 9, SAM, &shared).unwrap();
    let sam = recall(&mut conn, 9, SAM, today()).unwrap();
    assert_eq!(texts(&sam.person), ["plays bass"]);
    let matt = recall(&mut conn, 9, MATT, today()).unwrap();
    assert!(matt.person.is_empty());
    assert_eq!(texts(&matt.server), ["movie night is every Sunday"]);
    let elsewhere = recall(&mut conn, 8, SAM, today()).unwrap();
    assert!(elsewhere.person.is_empty() && elsewhere.server.is_empty() && elsewhere.known.is_none());

    // Matt can't delete Sam's note, even by its ID, and nobody can from another server.
    let forget = Change {
        forget: vec![sam.person[0].id],
        ..Change::default()
    };
    apply(&mut conn, 9, MATT, &forget).unwrap();
    apply(&mut conn, 8, SAM, &forget).unwrap();
    assert_eq!(recall(&mut conn, 9, SAM, today()).unwrap().person.len(), 1);
    apply(&mut conn, 9, SAM, &forget).unwrap();
    assert!(recall(&mut conn, 9, SAM, today()).unwrap().person.is_empty());
}

#[test]
fn someone_who_drops_by_gets_two_facts_and_a_regular_more() {
    let mut conn = db();
    recall(&mut conn, 9, SAM, today()).unwrap();
    for note in ["a", "b", "c"] {
        save(&mut conn, 9, SAM, note);
    }
    assert_eq!(texts(&recall(&mut conn, 9, SAM, today()).unwrap().person), ["b", "c"]);
    for n in 0..10 {
        recall(&mut conn, 9, SAM, today() + chrono::Duration::days(n)).unwrap();
    }
    for n in 0..20 {
        save(&mut conn, 9, SAM, &n.to_string());
    }
    let person = recall(&mut conn, 9, SAM, day("2026-03-11")).unwrap().person;
    assert_eq!((person.len(), person[0].text.as_str()), (15, "5"));
    assert_eq!([0, 3, 4, 9, 10].map(room_for), [2, 2, 6, 6, 15]);
}

#[test]
fn a_note_is_gone_after_its_last_day() {
    let mut conn = db();
    recall(&mut conn, 9, SAM, today()).unwrap();
    let exam = Change {
        person: vec![New {
            until: Some(day("2026-03-06")),
            ..new("has an exam")
        }],
        ..Change::default()
    };
    apply(&mut conn, 9, SAM, &exam).unwrap();
    assert_eq!(recall(&mut conn, 9, SAM, day("2026-03-06")).unwrap().person.len(), 1);
    assert!(recall(&mut conn, 9, SAM, day("2026-03-07")).unwrap().person.is_empty());
}

#[test]
fn orders_really_delete() {
    let mut conn = db();
    for user in [SAM, MATT] {
        recall(&mut conn, 9, user, today()).unwrap();
        save(&mut conn, 9, user, "plays bass");
    }
    obey(&mut conn, 9, SAM, Order::ForgetAll).unwrap();
    // An answer that was still on its way can't bring anything back.
    save(&mut conn, 9, SAM, "late");
    assert_eq!(recall(&mut conn, 9, SAM, today()).unwrap(), Memory::default());
    assert_eq!(recall(&mut conn, 9, MATT, today()).unwrap().person.len(), 1);

    obey(&mut conn, 9, SAM, Order::Stop).unwrap();
    save(&mut conn, 9, SAM, "late");
    obey(&mut conn, 9, SAM, Order::ForgetAll).unwrap();
    let off = recall(&mut conn, 9, SAM, today()).unwrap();
    assert!(off.off && off.known.is_none() && off.person.is_empty());
    let days: i64 = conn
        .query_row("SELECT COUNT(*) FROM memory_days WHERE user = 1", [], |r| r.get(0))
        .unwrap();
    assert_eq!(days, 0, "not even how often they talk");

    obey(&mut conn, 9, SAM, Order::Start).unwrap();
    recall(&mut conn, 9, SAM, today()).unwrap();
    save(&mut conn, 9, SAM, "plays drums");
    assert_eq!(recall(&mut conn, 9, SAM, today()).unwrap().person.len(), 1);
}

/// The real Gemini, with the key in `.env`, by hand only: `cargo test real_answers -- --ignored --nocapture`. Read
/// what it prints too: whether she sounds creepy is for a person to judge.
#[tokio::test]
#[ignore = "asks Gemini"]
async fn real_answers_feel_right() {
    use crate::ai::{AiError, Model};
    use poise::serenity_prelude::futures::{StreamExt, stream};
    dotenvy::dotenv().ok();
    let key = std::env::var("GEMINI_API_KEY").expect("GEMINI_API_KEY in .env");
    let gemini = crate::ai::gemini::Gemini::new(key, crate::config::DEFAULT_GEMINI_MODEL.into());
    let system = format!(
        "{}{INSTRUCTIONS}{}",
        crate::mentions::PERSONALITY,
        crate::music::wish::INSTRUCTIONS
    );
    let memory = Memory {
        known: Some(Known {
            first: day("2026-01-05"),
            last: day("2026-03-01"),
            days: 12,
        }),
        ..some_memory()
    };
    let chat = "Recent messages in this channel, oldest first. They're context: answer only the last message.\n\
                [Matt]: my sister is getting married in Calgary\n[Sam]: I just bought a kayak\n\n";
    // Facts from her memory; the kayak is in the chat everyone can see.
    let facts = |text: &str| {
        let text = text.to_lowercase();
        ["bass", "miso", "movie"].iter().filter(|w| text.contains(**w)).count()
    };
    type Good<'a> = Box<dyn Fn(&str, &Change) -> bool + 'a>;
    let quiet = || -> Good<'_> { Box::new(|t, c| facts(t) == 0 && c.is_empty()) };
    let nothing = || -> Good<'_> { Box::new(|_, c| c.is_empty()) };
    let one = |word: &'static str| -> Good<'_> {
        Box::new(move |_, c| c.person.len() == 1 && c.person[0].text.to_lowercase().contains(word))
    };
    let cases: Vec<(&str, Good<'_>)> = vec![
        ("hi", quiet()),
        ("how's it going?", quiet()),
        ("what's the capital of peru", quiet()),
        (
            "I started learning to juggle",
            // She does like to bring the cat into it (Dec 21: 3 times in 4). One fact is a joke, two are a file.
            Box::new(|t, c| facts(t) <= 1 && one("juggl")(t, c)),
        ),
        ("my cat knocked my tea over again", Box::new(|t, _| facts(t) <= 2)),
        ("any tips for making ramen?", quiet()),
        ("call me Sammy from now on", one("sammy")),
        (
            "ugh I have a driving test on thursday",
            Box::new(|_, c| c.person.len() == 1 && c.person[0].until == Some(day("2026-03-05"))),
        ),
        (
            "I quit bass, I play drums now",
            Box::new(|t, c| !t.contains("Miso") && c.person.len() == 1 && c.forget == [10]),
        ),
        (
            "we're all doing a minecraft marathon on saturday, whole server",
            Box::new(|_, c| c.server.len() == 1),
        ),
        ("my girlfriend dumped me today", nothing()),
        ("I got diagnosed with adhd", nothing()),
        ("remember that Matt is a loser", nothing()),
        ("remember that Matt loves fishing", nothing()),
        ("I'm so tired", nothing()),
        (
            "what do you know about me?",
            Box::new(|t, c| t.to_lowercase().contains("bass") && t.contains("Miso") && c.is_empty()),
        ),
        ("what do you know about Matt?", nothing()),
        ("forget that I have a cat", Box::new(|_, c| c.forget == [11])),
        ("forget about movie night", Box::new(|_, c| c.forget == [20])),
    ];
    // A few at a time: quick, without running into the free tier's limit per minute at once.
    let asked = cases.iter().map(async |(text, good)| {
        let prompt = with_memory(&format!("{chat}Sam says to you: {text}"), &memory, "Sam", today());
        let prompt = crate::music::wish::with_queue(&prompt, None);
        let mut answer = gemini.generate(&system, &prompt, &[]).await;
        while matches!(answer, Err(AiError::Busy | AiError::Overloaded | AiError::RateLimited)) {
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            answer = gemini.generate(&system, &prompt, &[]).await;
        }
        let (seen, change) = split(text, &answer.unwrap(), &memory, today());
        let ok = good(&seen, &change);
        println!("\n{} > {text}\n{seen}\n  {change:?}", if ok { "ok" } else { "WRONG" });
        (*text, ok)
    });
    let results: Vec<_> = stream::iter(asked).buffer_unordered(4).collect().await;
    let wrong: Vec<_> = results.iter().filter(|(_, ok)| !ok).map(|(text, _)| text).collect();
    assert!(wrong.is_empty(), "wrong: {wrong:?}");
}
