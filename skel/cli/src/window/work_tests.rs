//! Unit tests for desktop session approval queuing and baseline-commit diff comparisons (`window/work.rs`).

use skel_events::window::Compared;

use super::*;
use crate::worktree::tests::Repository;

#[tokio::test]
async fn questions_that_wait_are_one() {
    let (ask, asked) = mpsc::unbounded_channel();
    let mut jobs = Jobs { asked, next: None };
    let bring = |digest: &str| Job::Bring(digest.into());
    for job in [
        Job::Compare,
        Job::Compare,
        Job::Compare,
        bring("a"),
        bring("a"),
        Job::Compare,
        bring("b"),
        Job::Compare,
        Job::Compare,
    ] {
        ask.send(job).unwrap();
    }
    let mut done = vec![];
    for _ in 0..6 {
        done.extend(jobs.next().await);
    }
    // Each thing that is to be done is, and in its order.
    let all = [
        Job::Compare,
        bring("a"),
        bring("a"),
        Job::Compare,
        bring("b"),
        Job::Compare,
    ];
    assert_eq!(done, all);
    // One that comes later gets an answer of its own.
    ask.send(Job::Compare).unwrap();
    assert_eq!(jobs.next().await, Some(Job::Compare));
    drop(ask);
    assert_eq!(jobs.next().await, None);
}

/// A session of the window in this folder, and what it is told.
async fn asks(session: &Session, home: &std::path::Path, away: bool, jobs: Vec<Job>) -> Vec<Down> {
    let (say, mut said) = mpsc::unbounded_channel();
    let (ask, asked) = mpsc::unbounded_channel();
    for job in jobs {
        ask.send(job).unwrap();
    }
    drop(ask);
    let own = Worker::new(session, Some(home.into()), away, Arc::default());
    own.serve(asked, Downs(say)).await;
    let mut all = vec![];
    while let Some(down) = said.recv().await {
        all.push(down);
    }
    all
}

fn fault(downs: &[Down]) -> String {
    match downs {
        [
            Down::Compared(Compared {
                fault: Some(why), ..
            }),
        ] => why.clone(),
        [Down::Brought(Brought::Refused { why })] => why.clone(),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_session_is_compared_with_the_commit_that_it_began_at() {
    let own = Repository::new();
    let (home, work) = (own.home(), own.work());
    let compare = || vec![Job::Compare];
    // Nothing was said yet, so there is no record.
    let mut session = Session {
        cwd: work.clone(),
        file: Some(home.join("sessions/none.jsonl")),
        ..Session::default()
    };
    std::fs::write(work.join("a.txt"), "uno\n").unwrap();
    let count = |downs: Vec<Down>| match &downs[..] {
        [Down::Compared(own)] => (own.changes.len(), own.fault.clone()),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        count(asks(&session, &home, false, compare()).await),
        (1, None)
    );

    // From then on its record says it, also after others were made.
    let (_, file) = crate::sessions::tests::save(&home, &work, 0, "p", "go", "Done.");
    let head = crate::worktree::review::head(&work).unwrap();
    let text = std::fs::read_to_string(&file).unwrap();
    let git = format!("\"payload\":{{\"git\":{{\"commit_hash\":\"{head}\"}},");
    std::fs::write(&file, text.replacen("\"payload\":{", &git, 1)).unwrap();
    own.git(&["commit", "-qam", "uno"]);
    session.file = Some(file.clone());
    assert_eq!(
        count(asks(&session, &home, false, compare()).await),
        (1, None)
    );
    session.resumed = true;
    assert_eq!(
        count(asks(&session, &home, false, compare()).await),
        (1, None)
    );

    // Without it nothing is made up for a session that is resumed.
    std::fs::write(&file, text).unwrap();
    let why = fault(&asks(&session, &home, false, compare()).await);
    assert!(why.contains("names no commit to compare with"), "{why}");
    let why = fault(&asks(&session, &home, false, vec![Job::Bring("d".into())]).await);
    assert_eq!(why, "The session's record names no commit to compare with");
    // A new one goes by what was seen as it began, where the record missed it.
    session.resumed = false;
    assert_eq!(
        count(asks(&session, &home, false, compare()).await),
        (0, None)
    );
    session.resumed = true;
    std::fs::remove_file(&file).unwrap();
    let why = fault(&asks(&session, &home, false, compare()).await);
    assert!(why.contains("read the session's record"), "{why}");
    let why = fault(&asks(&session, &home, true, compare()).await);
    assert!(why.contains("on another machine"), "{why}");
}
