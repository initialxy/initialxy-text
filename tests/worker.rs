use initialxy_text::find::Search;
use initialxy_text::tab::TabId;
use initialxy_text::worker::{
    compute_find, compute_replace_all, run_job, Generation, Job, JobKind, JobQueue, WorkerResult,
    WorkerTarget,
};
use initialxy_text::workspace::LeafId;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

#[test]
fn result_targets_are_explicit() {
    let find = WorkerResult::Find {
        generation: 1,
        leaf_id: LeafId(3),
        tab_uid: TabId(7),
        outcome: Ok(Vec::new()),
    };
    assert_eq!(find.target(), WorkerTarget::Find(LeafId(3), TabId(7)));
    let preview = WorkerResult::Preview {
        generation: 2,
        source_path: std::path::PathBuf::from("/tmp/a.md"),
        batch: initialxy_text::preview::RenderBatch::from_ops(Vec::new()),
    };
    assert_eq!(
        preview.target(),
        WorkerTarget::Preview(std::path::PathBuf::from("/tmp/a.md"))
    );
}

fn counter() -> Arc<AtomicU64> {
    Arc::new(AtomicU64::new(1))
}

fn search(pattern: &str, use_regex: bool) -> Search {
    Search {
        pattern: pattern.into(),
        use_regex,
        case: false,
        word: false,
    }
}

fn find_job(counter: &Arc<AtomicU64>, generation: u64) -> Job {
    Job::Find {
        gen: Generation::new(counter.clone(), generation),
        leaf_id: LeafId(3),
        tab_uid: TabId(7),
        text: Arc::from("hello"),
        search: search("ell", false),
    }
}

fn replace_all_job(replace_counter: &Arc<AtomicU64>, document_counter: &Arc<AtomicU64>) -> Job {
    Job::ReplaceAll {
        gen: Generation::new(replace_counter.clone(), 1),
        document_generation: Generation::new(document_counter.clone(), 1),
        leaf_id: LeafId(3),
        tab_uid: TabId(7),
        text: Arc::from("a a"),
        search: search("a", false),
        template: "b".into(),
    }
}

#[test]
fn compute_find_basic_cases() {
    // Non-ASCII: byte offsets would land past the second match.
    assert_eq!(
        compute_find("héllo héllo", &search("héllo", false)).unwrap(),
        vec![(0, 5), (6, 11)]
    );
    assert_eq!(
        compute_find("aaa bbb", &search("a+", true)).unwrap(),
        vec![(0, 3)]
    );
    assert_eq!(
        compute_find("no match", &search("zzz", false)).unwrap(),
        Vec::<(usize, usize)>::new()
    );
    assert!(compute_find("text", &search("(", true)).is_err());
}

#[test]
fn compute_replace_all_cases() {
    // Group expansion, and invalid regex is an error.
    assert_eq!(
        compute_replace_all("foo 1 bar 2", &search(r"\d", true), "$0!").unwrap(),
        "foo 1! bar 2!"
    );
    assert_eq!(
        compute_replace_all("a1 b2", &search(r"(\w)(\d)", true), "$2$1").unwrap(),
        "1a 2b"
    );
    assert!(compute_replace_all("x", &search("(", true), "").is_err());
    // `^` / `$` insert at every line start/end, including the final
    // empty line after a trailing newline.
    assert_eq!(
        compute_replace_all("a\nb\nc", &search("^", true), ">> ").unwrap(),
        ">> a\n>> b\n>> c"
    );
    assert_eq!(
        compute_replace_all("a\nb\nc", &search("$", true), "!").unwrap(),
        "a!\nb!\nc!"
    );
    assert_eq!(
        compute_replace_all("a\nb\n", &search("^", true), "> ").unwrap(),
        "> a\n> b\n> "
    );
    assert_eq!(
        compute_replace_all("a\nb\n", &search("$", true), "!").unwrap(),
        "a!\nb!\n!"
    );
    assert_eq!(
        compute_replace_all("a\nb", &search(r"^(.+)", true), "> $1").unwrap(),
        "> a\n> b"
    );
    // A cross-line match is replaced as one match.
    assert_eq!(
        compute_replace_all(
            "zzz\nabcde\nfg\nxabcde\nfgh",
            &search(r"^abcde\nfg", true),
            "X"
        )
        .unwrap(),
        "zzz\nX\nxabcde\nfgh"
    );
    // Regex mode: `\n` / `\t` insert real breaks/tabs, `$n` expands.
    assert_eq!(
        compute_replace_all("a", &search("a", true), r"a\nb").unwrap(),
        "a\nb"
    );
    assert_eq!(
        compute_replace_all("foo bar", &search(r"(\w+) (\w+)", true), r"$2\t$1").unwrap(),
        "bar\tfoo"
    );
    // Plain mode: the template is literal, `\n` stays two characters
    // and `$1` is not a group reference.
    assert_eq!(
        compute_replace_all("a", &search("a", false), r"\n$1").unwrap(),
        r"\n$1"
    );
    assert_eq!(
        compute_replace_all("a a", &search("a", false), r"\t").unwrap(),
        r"\t \t"
    );
}

#[test]
fn compute_find_multiline_cases() {
    // VS Code: `^abcde\nfg` matches the line 2-3 pair only, and
    // `fg$` matches line 3 only (not `fgh` on line 5).
    let text = "zzz\nabcde\nfg\nxabcde\nfgh";
    assert_eq!(
        compute_find(text, &search(r"^abcde\nfg", true)).unwrap(),
        vec![(4, 12)]
    );
    assert_eq!(
        compute_find(text, &search(r"fg$", true)).unwrap(),
        vec![(10, 12)]
    );
    // `^` / `$` hit every line, including the empty final line after
    // a trailing newline.
    assert_eq!(
        compute_find("a\nb\n", &search("^", true)).unwrap(),
        vec![(0, 0), (2, 2), (4, 4)]
    );
    assert_eq!(
        compute_find("a\nb\n", &search("$", true)).unwrap(),
        vec![(1, 1), (3, 3), (4, 4)]
    );
    // A plain pattern with a literal newline also crosses lines
    // (without the `^` anchor, the `xabcde` / `fgh` pair matches too).
    assert_eq!(
        compute_find(text, &search("abcde\nfg", false)).unwrap(),
        vec![(4, 12), (14, 22)]
    );
    // Without a `\n` escape, search is line by line: `\s` alone does
    // not match the line break, and `.` / `[^x]` do not either.
    assert_eq!(
        compute_find("a\nb", &search(r"a\sb", true)).unwrap(),
        Vec::<(usize, usize)>::new()
    );
    assert_eq!(
        compute_find("a\nb", &search(r"a.*b", true)).unwrap(),
        Vec::<(usize, usize)>::new()
    );
    assert_eq!(
        compute_find("a\nb", &search(r"[^x]", true)).unwrap(),
        vec![(0, 1), (2, 3)]
    );
    // An explicit `\n` in the pattern switches to whole-document
    // search, so the match spans the break.
    assert_eq!(
        compute_find("a\nb", &search(r"a\nb", true)).unwrap(),
        vec![(0, 3)]
    );
    assert_eq!(
        compute_find("a\nb", &search(r"a.*\nb", true)).unwrap(),
        vec![(0, 3)]
    );
}

#[test]
fn replace_all_generation_tracks_document() {
    let replace = counter();
    let document = counter();
    let job = replace_all_job(&replace, &document);
    assert!(job.is_current());
    document.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    assert!(!job.is_current(), "document edit invalidates pending job");
    // A current job's result preserves the document revision.
    let replace = counter();
    let document = counter();
    let result = run_job(replace_all_job(&replace, &document));
    match result {
        WorkerResult::ReplaceAll {
            document_revision,
            outcome,
            ..
        } => {
            assert_eq!(document_revision, 1);
            assert_eq!(outcome.unwrap(), "b b");
        }
        _ => panic!("expected ReplaceAll result"),
    }
}

#[test]
fn queue_coalescing_and_currency() {
    // Latest-wins within the same destination.
    let queue = JobQueue::new();
    let c = counter();
    queue.submit(find_job(&c, 1));
    queue.submit(find_job(&c, 2));
    assert_eq!(queue.pending_kinds(), vec![JobKind::Find]);
    // Different panes are not coalesced.
    let queue = JobQueue::new();
    let mut first = find_job(&c, 1);
    let mut second = find_job(&c, 1);
    if let Job::Find { leaf_id, .. } = &mut first {
        *leaf_id = LeafId(1);
    }
    if let Job::Find { leaf_id, .. } = &mut second {
        *leaf_id = LeafId(2);
    }
    queue.submit(first);
    queue.submit(second);
    assert_eq!(queue.pending_kinds(), vec![JobKind::Find, JobKind::Find]);
    // Preview jobs coalesce only within the same source.
    let queue = JobQueue::new();
    let a = counter();
    let b = counter();
    let preview_job = |counter: &Arc<AtomicU64>, generation, source: &str| Job::Preview {
        gen: Generation::new(counter.clone(), generation),
        source_path: std::path::PathBuf::from(source),
        text: Arc::from("# snapshot"),
    };
    queue.submit(preview_job(&a, 1, "/tmp/a.md"));
    queue.submit(preview_job(&a, 2, "/tmp/a.md"));
    queue.submit(preview_job(&b, 1, "/tmp/b.md"));
    let sources = queue.pending_preview_sources();
    assert_eq!(sources.len(), 2);
    assert!(sources.contains(&std::path::PathBuf::from("/tmp/a.md")));
    assert!(sources.contains(&std::path::PathBuf::from("/tmp/b.md")));
    // Discrete Load jobs are never coalesced.
    let queue = JobQueue::new();
    queue.submit(Job::Load {
        uid: TabId(1),
        path: std::path::PathBuf::from("/tmp/a"),
    });
    queue.submit(Job::Load {
        uid: TabId(2),
        path: std::path::PathBuf::from("/tmp/b"),
    });
    assert_eq!(queue.pending_kinds(), vec![JobKind::Load, JobKind::Load]);
    // Stale generations are not current.
    let c = Arc::new(AtomicU64::new(2));
    assert!(!find_job(&c, 1).is_current());
    assert!(find_job(&c, 2).is_current());
}

#[test]
fn spellcheck_jobs_have_explicit_targets_and_revision_guards() {
    let generation_counter = counter();
    let document = counter();
    let job = Job::Spellcheck {
        gen: Generation::new(generation_counter.clone(), 1),
        document_generation: Generation::new(document.clone(), 1),
        tab_uid: TabId(7),
        text: Arc::from(""),
    };
    assert!(job.is_current());
    document.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    assert!(!job.is_current());
    generation_counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);

    let result = run_job(Job::Spellcheck {
        gen: Generation::new(generation_counter.clone(), 2),
        document_generation: Generation::new(document, 2),
        tab_uid: TabId(7),
        text: Arc::from(""),
    });
    assert_eq!(result.target(), WorkerTarget::Spellcheck(TabId(7)));
    let WorkerResult::Spellcheck {
        generation,
        document_revision,
        tab_uid,
        outcome,
    } = result
    else {
        panic!("expected Spellcheck result");
    };
    assert_eq!((generation, document_revision, tab_uid), (2, 2, TabId(7)));
    assert!(outcome.unwrap().is_empty());

    let queue = JobQueue::new();
    let spell = |tab_uid, generation| Job::Spellcheck {
        gen: Generation::new(generation_counter.clone(), generation),
        document_generation: Generation::new(counter(), 1),
        tab_uid,
        text: Arc::from(""),
    };
    queue.submit(spell(TabId(1), 1));
    queue.submit(spell(TabId(1), 2));
    queue.submit(spell(TabId(2), 1));
    assert_eq!(
        queue.pending_kinds(),
        vec![JobKind::Spellcheck, JobKind::Spellcheck]
    );
}

#[test]
fn load_non_utf8_falls_back_to_lossy() {
    let root = std::env::temp_dir().join(format!("initialxy-load-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("latin1.txt");
    std::fs::write(&path, b"caf\xe9\n").unwrap();
    let result = run_job(Job::Load {
        uid: TabId(1),
        path,
    });
    let WorkerResult::Load { outcome, .. } = result else {
        panic!("expected Load result");
    };
    let outcome = outcome.expect("non-UTF-8 load should fall back to lossy");
    assert!(outcome.lossy);
    assert_eq!(outcome.text, "caf\u{fffd}\n");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn external_check_reports_only_changed_mtimes() {
    let root = std::env::temp_dir().join(format!("initialxy-ext-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("watched.txt");
    std::fs::write(&path, "one").unwrap();
    let current = initialxy_text::files::modified_time(&path).unwrap();
    let stale = current - std::time::Duration::from_secs(60);
    let counter = Arc::new(AtomicU64::new(1));
    let result = run_job(Job::ExternalCheck {
        gen: Generation::new(counter.clone(), 1),
        entries: vec![(path.clone(), stale)], // path reused below
    });
    let WorkerResult::ExternalCheck {
        generation,
        entries,
    } = result
    else {
        panic!("expected ExternalCheck result");
    };
    assert_eq!(generation, 1);
    assert_eq!(entries, vec![(path.clone(), current)]);
    let result = run_job(Job::ExternalCheck {
        gen: Generation::new(counter, 1),
        entries: vec![(path.clone(), current)],
    });
    let WorkerResult::ExternalCheck {
        generation,
        entries,
    } = result
    else {
        panic!("expected ExternalCheck result");
    };
    assert_eq!(generation, 1);
    assert!(entries.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn load_missing_file_is_an_error() {
    let result = run_job(Job::Load {
        uid: TabId(1),
        path: std::path::PathBuf::from("/definitely/not/a/real/file.txt"),
    });
    let WorkerResult::Load { outcome, .. } = result else {
        panic!("expected Load result");
    };
    assert!(outcome.is_err());
}
