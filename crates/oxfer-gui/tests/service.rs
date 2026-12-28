//! Headless tests of the GUI service, using `LocalFs` as the "remote" side
//! and a scripted prompter for all interactive questions.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use oxfer_config::MemoryStore;
use oxfer_core::LocalFs;
use oxfer_dragout::Payload;
use oxfer_gui::service::{
    AuthDto, ChmodDto, ConflictChoice, ConnectEnv, ConnectRequest, CredentialDto, EntryKindDto,
    EventSink, HostKeyChoice, OverwriteDto, ProfileDto, ProfileStore, Prompt, PromptAnswer,
    PromptBroker, PromptEvent, ProtocolDto, QuickAuth, QuickConnect, ScriptedPrompter, SecretKind,
    SecretString, SessionManager, TerminalEvent, TerminalSink, TransferEvent, TransferOptionsDto,
    TransferRequest, TunnelRequest, LOCAL_SESSION,
};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

struct Fixture {
    svc: Arc<SessionManager>,
    events: UnboundedReceiver<TransferEvent>,
    remote: String,
    dir: tempfile::TempDir,
}

fn fixture() -> Fixture {
    fixture_with_env(ConnectEnv::default())
}

fn fixture_with_env(env: ConnectEnv) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let (tx, events) = unbounded_channel();
    let sink: Arc<dyn EventSink> = Arc::new(move |e: TransferEvent| {
        let _ = tx.send(e);
    });
    let profiles = ProfileStore::new(
        dir.path().join("config.toml"),
        Arc::new(MemoryStore::default()),
    );
    let svc = SessionManager::with_local_home(profiles, env, sink, path(dir.path()));
    let remote = svc
        .add_session(Arc::new(LocalFs), "fake", ProtocolDto::Sftp, "/")
        .id;
    std::fs::create_dir(dir.path().join("src")).unwrap();
    std::fs::create_dir(dir.path().join("dst")).unwrap();
    Fixture {
        svc,
        events,
        remote,
        dir,
    }
}

fn path(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

impl Fixture {
    fn p(&self, rel: &str) -> String {
        path(&self.dir.path().join(rel))
    }

    fn write(&self, rel: &str, content: &str) {
        let p = self.dir.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.dir.path().join(rel)).unwrap()
    }

    fn request(&self, sources: &[&str], overwrite: OverwriteDto) -> TransferRequest {
        TransferRequest {
            src_session: LOCAL_SESSION.into(),
            dst_session: self.remote.clone(),
            sources: sources.iter().map(|s| self.p(s)).collect(),
            dest_dir: self.p("dst"),
            options: TransferOptionsDto {
                overwrite,
                ..Default::default()
            },
        }
    }

    /// Collect events until `Done` of transfer `id`.
    async fn wait_done(&mut self, id: u64) -> Vec<TransferEvent> {
        let mut out = Vec::new();
        loop {
            let ev = tokio::time::timeout(Duration::from_secs(20), self.events.recv())
                .await
                .expect("timed out waiting for transfer events")
                .expect("event channel closed");
            let done = matches!(ev, TransferEvent::Done { transfer_id, .. } if transfer_id == id);
            out.push(ev);
            if done {
                return out;
            }
        }
    }

    fn drain(&mut self) -> Vec<TransferEvent> {
        let mut v = Vec::new();
        while let Ok(e) = self.events.try_recv() {
            v.push(e);
        }
        v
    }
}

fn done_counts(events: &[TransferEvent]) -> (usize, usize, usize, bool) {
    match events.last() {
        Some(TransferEvent::Done {
            completed,
            skipped,
            failed,
            cancelled,
            ..
        }) => (*completed, *skipped, *failed, *cancelled),
        other => panic!("last event is not Done: {other:?}"),
    }
}

#[tokio::test]
async fn file_operations() {
    let f = fixture();
    let svc = &f.svc;
    f.write("src/a.txt", "hello");
    f.write("src/sub/deep/b.txt", "x");

    let sessions = svc.sessions();
    assert_eq!(sessions.len(), 2);
    assert_eq!(
        sessions.iter().find(|s| s.id == "local").unwrap().home,
        path(f.dir.path())
    );

    let mut names: Vec<_> = svc
        .list_dir(&f.remote, &f.p("src"))
        .await
        .unwrap()
        .into_iter()
        .map(|e| (e.name, e.kind))
        .collect();
    names.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        names,
        [
            ("a.txt".to_string(), EntryKindDto::File),
            ("sub".to_string(), EntryKindDto::Dir)
        ]
    );
    let st = svc.stat(&f.remote, &f.p("src/a.txt")).await.unwrap();
    assert_eq!((st.size, st.name.as_str()), (5, "a.txt"));
    assert!(st.modified.unwrap() > 0);

    svc.mkdir(&f.remote, &f.p("src/new")).await.unwrap();
    assert_eq!(
        svc.mkdir(&f.remote, &f.p("src/new"))
            .await
            .unwrap_err()
            .code,
        "alreadyExists"
    );

    svc.rename(&f.remote, &f.p("src/a.txt"), &f.p("src/c.txt"))
        .await
        .unwrap();
    assert_eq!(f.read("src/c.txt"), "hello");
    // never overwrite on rename
    let e = svc
        .rename(&f.remote, &f.p("src/c.txt"), &f.p("src/new"))
        .await
        .unwrap_err();
    assert_eq!(e.code, "alreadyExists");

    svc.delete(&f.remote, &[f.p("src/sub"), f.p("src/c.txt")])
        .await
        .unwrap();
    let left: Vec<_> = svc
        .list_dir(&f.remote, &f.p("src"))
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(left, ["new"]);
    assert_eq!(
        svc.stat(&f.remote, &f.p("src/nope"))
            .await
            .unwrap_err()
            .code,
        "notFound"
    );
    assert_eq!(
        svc.delete(&f.remote, &["/".into()]).await.unwrap_err().code,
        "invalid"
    );
    // permissions, only ever inside the temporary directory of this test
    let chmod = |mode, recursive| ChmodDto {
        mode,
        keep_special: true,
        recursive,
        dirs_executable: true,
    };
    let target = [f.p("src/new")];
    let report = svc
        .set_permissions(&f.remote, &target, chmod(0o755, true))
        .await
        .unwrap();
    assert_eq!(report.failed, 0);
    assert!(report.changed >= 1);
    let e = svc
        .set_permissions(&f.remote, &target, chmod(0o10000, false))
        .await
        .unwrap_err();
    assert_eq!(e.code, "invalid");

    // sessions
    assert_eq!(
        svc.list_dir("s999", "/").await.unwrap_err().code,
        "unknownSession"
    );
    assert_eq!(svc.disconnect(LOCAL_SESSION).unwrap_err().code, "invalid");
    svc.disconnect(&f.remote).unwrap();
    assert_eq!(svc.sessions().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn transfer_reports_events() {
    let mut f = fixture();
    f.write("src/a.txt", "aaaa");
    f.write("src/dir/b.txt", "bb");
    f.write("src/dir/sub/c.txt", "c");
    let prompter = ScriptedPrompter::new([]);
    let id = f
        .svc
        .start_transfer(
            f.request(&["src/a.txt", "src/dir"], OverwriteDto::Ask),
            prompter.clone(),
        )
        .await
        .unwrap();
    let events = f.wait_done(id).await;
    assert!(matches!(
        &events[0],
        TransferEvent::Queued { transfer_id, sources, retry_of: None, .. }
            if *transfer_id == id && sources.len() == 2
    ));
    assert!(events.iter().any(|e| matches!(
        e,
        TransferEvent::Planned {
            files: 3,
            bytes: 7,
            ..
        }
    )));
    let started = events
        .iter()
        .filter(|e| matches!(e, TransferEvent::Started { .. }))
        .count();
    let finished = events
        .iter()
        .filter(|e| matches!(e, TransferEvent::Finished { .. }))
        .count();
    assert_eq!((started, finished), (3, 3));
    assert!(events.iter().any(|e| matches!(
        e,
        TransferEvent::Progress { done, total, .. } if done == total
    )));
    assert_eq!(done_counts(&events), (3, 0, 0, false));
    assert_eq!(f.read("dst/a.txt"), "aaaa");
    assert_eq!(f.read("dst/dir/sub/c.txt"), "c");
    assert!(prompter.asked().is_empty(), "no conflicts expected");
    assert!(f.svc.is_transfer_done(id).unwrap());

    // JSON shape for the UI
    let v = serde_json::to_value(&events[0]).unwrap();
    assert_eq!(v["type"], "queued");
    assert!(v.get("transferId").is_some() && v.get("destDir").is_some());

    // nothing left to retry
    assert_eq!(
        f.svc
            .retry_transfer(id, prompter.clone())
            .await
            .unwrap_err()
            .code,
        "invalid"
    );
    f.svc.clear_finished();
    assert_eq!(
        f.svc.pause_transfer(id).unwrap_err().code,
        "unknownTransfer"
    );
}

#[tokio::test]
async fn pause_and_resume() {
    // current-thread runtime: the transfer task cannot run before we pause it
    let mut f = fixture();
    f.write("src/a.txt", "data");
    let id = f
        .svc
        .start_transfer(
            f.request(&["src/a.txt"], OverwriteDto::Overwrite),
            ScriptedPrompter::new([]),
        )
        .await
        .unwrap();
    f.svc.pause_transfer(id).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let so_far = f.drain();
    assert!(so_far
        .iter()
        .any(|e| matches!(e, TransferEvent::Paused { .. })));
    assert!(
        !so_far.iter().any(|e| matches!(
            e,
            TransferEvent::Finished { .. } | TransferEvent::Done { .. }
        )),
        "{so_far:?}"
    );
    assert!(!f.dir.path().join("dst/a.txt").exists());
    assert!(!f.svc.is_transfer_done(id).unwrap());

    f.svc.resume_transfer(id).unwrap();
    let events = f.wait_done(id).await;
    assert!(matches!(events[0], TransferEvent::Resumed { .. }));
    assert_eq!(done_counts(&events), (1, 0, 0, false));
    assert_eq!(f.read("dst/a.txt"), "data");
}

#[tokio::test]
async fn cancel_then_retry() {
    let mut f = fixture();
    f.write("src/d/a.txt", "1");
    f.write("src/d/b.txt", "22");
    let prompter = ScriptedPrompter::new([]);
    let id = f
        .svc
        .start_transfer(
            f.request(&["src/d"], OverwriteDto::Overwrite),
            prompter.clone(),
        )
        .await
        .unwrap();
    f.svc.pause_transfer(id).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    f.svc.cancel_transfer(id).unwrap();
    let events = f.wait_done(id).await;
    let (completed, _, failed, cancelled) = done_counts(&events);
    assert_eq!((completed, failed, cancelled), (0, 0, true));
    assert!(!f.dir.path().join("dst/d/a.txt").exists());

    let retry = f.svc.retry_transfer(id, prompter).await.unwrap();
    assert_ne!(retry, id);
    let events = f.wait_done(retry).await;
    assert!(events.iter().any(|e| matches!(
        e,
        TransferEvent::Queued { retry_of: Some(r), .. } if *r == id
    )));
    assert_eq!(done_counts(&events), (2, 0, 0, false));
    assert_eq!(f.read("dst/d/b.txt"), "22");
}

#[tokio::test(flavor = "multi_thread")]
async fn planning_failure_and_validation() {
    let mut f = fixture();
    let prompter = ScriptedPrompter::new([]);
    let id = f
        .svc
        .start_transfer(
            f.request(&["src/missing.txt"], OverwriteDto::Overwrite),
            prompter.clone(),
        )
        .await
        .unwrap();
    let events = f.wait_done(id).await;
    assert!(events.iter().any(|e| matches!(
        e,
        TransferEvent::Failed { job_id: None, error, .. } if error.contains("not found")
    )));
    assert_eq!(done_counts(&events), (0, 0, 1, false));

    // retry re-plans; now the file exists
    f.write("src/missing.txt", "here");
    let retry = f.svc.retry_transfer(id, prompter.clone()).await.unwrap();
    let events = f.wait_done(retry).await;
    assert_eq!(done_counts(&events), (1, 0, 0, false));

    // same directory / into itself / empty / unknown session
    let mut same = f.request(&["src/missing.txt"], OverwriteDto::Overwrite);
    same.dst_session = LOCAL_SESSION.into();
    same.dest_dir = f.p("src");
    assert_eq!(
        f.svc
            .start_transfer(same.clone(), prompter.clone())
            .await
            .unwrap_err()
            .code,
        "invalid"
    );
    same.sources = vec![f.p("src")];
    same.dest_dir = f.p("src/inner");
    assert_eq!(
        f.svc
            .start_transfer(same.clone(), prompter.clone())
            .await
            .unwrap_err()
            .code,
        "invalid"
    );
    same.sources.clear();
    assert!(f
        .svc
        .start_transfer(same.clone(), prompter.clone())
        .await
        .is_err());
    let mut bad = f.request(&["src/missing.txt"], OverwriteDto::Overwrite);
    bad.dst_session = "nope".into();
    assert_eq!(
        f.svc.start_transfer(bad, prompter).await.unwrap_err().code,
        "unknownSession"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn conflicts_are_asked_with_apply_to_all() {
    let mut f = fixture();
    for n in ["a", "b", "c"] {
        f.write(&format!("src/{n}.txt"), "new");
        f.write(&format!("dst/{n}.txt"), "old");
    }
    let prompter = ScriptedPrompter::new([
        PromptAnswer::Conflict {
            action: ConflictChoice::Overwrite,
            apply_to_all: false,
        },
        PromptAnswer::Conflict {
            action: ConflictChoice::Skip,
            apply_to_all: true,
        },
    ]);
    let id = f
        .svc
        .start_transfer(
            f.request(&["src/a.txt", "src/b.txt", "src/c.txt"], OverwriteDto::Ask),
            prompter.clone(),
        )
        .await
        .unwrap();
    let events = f.wait_done(id).await;
    let asked = prompter.asked();
    assert_eq!(asked.len(), 2, "apply-to-all must stop further questions");
    assert!(matches!(
        &asked[0],
        Prompt::Conflict { transfer_id, src, dst }
            if *transfer_id == id && src.size == 3 && dst.size == 3
    ));
    assert_eq!(done_counts(&events), (1, 2, 0, false));
    let skipped: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            TransferEvent::Skipped { path, reason, .. } => Some((path.clone(), reason.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(skipped.len(), 2);
    assert!(skipped
        .iter()
        .all(|(p, r)| p.ends_with(".txt") && r == "skipped by user"));
    let contents: Vec<_> = ["a", "b", "c"]
        .iter()
        .map(|n| f.read(&format!("dst/{n}.txt")))
        .collect();
    assert_eq!(contents.iter().filter(|c| *c == "new").count(), 1);

    // policy "skip" never asks
    let prompter = ScriptedPrompter::new([]);
    let id = f
        .svc
        .start_transfer(
            f.request(&["src/a.txt"], OverwriteDto::Skip),
            prompter.clone(),
        )
        .await
        .unwrap();
    assert_eq!(done_counts(&f.wait_done(id).await), (0, 1, 0, false));
    assert!(prompter.asked().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn interactive_connect_questions() {
    let f = fixture();
    // SFTP with password auth and no password: asks; dismissing cancels.
    let prompter = ScriptedPrompter::new([PromptAnswer::Cancel]);
    let req = ConnectRequest::Quick(QuickConnect {
        protocol: ProtocolDto::Sftp,
        host: "127.0.0.1".into(),
        port: Some(1),
        user: Some("bob".into()),
        auth: QuickAuth::Password,
        password: None,
        key_path: None,
        remote_dir: None,
        insecure_tls: false,
        credential: None,
    });
    let e = f.svc.connect(req, prompter.clone()).await.unwrap_err();
    assert_eq!(e.code, "cancelled");
    assert!(matches!(
        &prompter.asked()[..],
        [Prompt::Password { user, secret: SecretKind::Password, retry: false, .. }] if user == "bob"
    ));

    // Plain FTP must be confirmed first.
    let prompter = ScriptedPrompter::new([PromptAnswer::Confirm { ok: false }]);
    let req: ConnectRequest = serde_json::from_value(serde_json::json!({
        "kind": "quick",
        "protocol": "ftp",
        "host": "127.0.0.1",
        "port": 1,
        "user": "u",
        "auth": "password",
        "password": "p"
    }))
    .unwrap();
    let e = f.svc.connect(req, prompter.clone()).await.unwrap_err();
    assert_eq!(e.code, "cancelled");
    assert!(matches!(
        &prompter.asked()[..],
        [Prompt::Confirm { danger: true, .. }]
    ));

    // unknown profile
    let e = f
        .svc
        .connect(
            ConnectRequest::Profile {
                name: "nope".into(),
            },
            ScriptedPrompter::new([]),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, "notFound");
}

macro_rules! server {
    ($tag:expr) => {
        match oxfer_testutil::Server::start($tag) {
            Some(s) => s,
            None => {
                eprintln!("skipping: sshd not available");
                return;
            }
        }
    };
}

#[tokio::test(flavor = "multi_thread")]
async fn terminal_runs_commands_over_ssh() {
    let srv = server!("gui-term");
    let empty_cfg = srv.dir.path().join("ssh_config");
    std::fs::write(&empty_cfg, "").unwrap();
    let f = fixture_with_env(ConnectEnv {
        ssh_config: Some(empty_cfg),
        known_hosts: Some(srv.known_hosts()),
        use_default_identities: false,
    });
    let quick = QuickConnect {
        protocol: ProtocolDto::Sftp,
        host: "127.0.0.1".into(),
        port: Some(srv.port),
        user: Some(srv.user()),
        auth: QuickAuth::KeyFile,
        password: None,
        key_path: Some(path(&srv.client_key())),
        remote_dir: None,
        insecure_tls: false,
        credential: None,
    };
    let prompter = ScriptedPrompter::new([PromptAnswer::HostKey {
        decision: HostKeyChoice::AcceptAndSave,
    }]);
    let session = f
        .svc
        .connect(ConnectRequest::Quick(quick), prompter)
        .await
        .unwrap();

    // The local session has no shell.
    let (tx, mut rx) = unbounded_channel();
    let sink: Arc<dyn TerminalSink> = Arc::new(move |e: TerminalEvent| {
        let _ = tx.send(e);
    });
    let e = f
        .svc
        .open_terminal(LOCAL_SESSION, 80, 24, sink.clone())
        .await
        .unwrap_err();
    assert_eq!(e.code, "invalid");

    let id = f
        .svc
        .open_terminal(&session.id, 80, 24, sink)
        .await
        .unwrap();
    f.svc
        .terminal_write(id, b"echo oxfer-$((6*7))\n")
        .await
        .unwrap();
    f.svc.terminal_resize(id, 100, 30).await.unwrap();

    let mut seen = Vec::new();
    let mut closed = false;
    let mut exited = false;
    tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(ev) = rx.recv().await {
            match ev {
                TerminalEvent::Output { terminal_id, data } => {
                    assert_eq!(terminal_id, id);
                    seen.extend(data);
                    // The echoed command line contains `$((6*7))`; only the
                    // command's output contains the product.
                    if !exited && String::from_utf8_lossy(&seen).contains("oxfer-42") {
                        exited = true;
                        f.svc.terminal_write(id, b"exit\n").await.unwrap();
                    }
                }
                TerminalEvent::Closed { terminal_id } => {
                    assert_eq!(terminal_id, id);
                    closed = true;
                    break;
                }
            }
        }
    })
    .await
    .expect("terminal did not finish");
    assert!(
        exited,
        "no command output in {:?}",
        String::from_utf8_lossy(&seen)
    );
    assert!(closed);
}

#[tokio::test(flavor = "multi_thread")]
async fn sftp_end_to_end_with_host_key_prompt() {
    let srv = server!("gui");
    let empty_cfg = srv.dir.path().join("ssh_config");
    std::fs::write(&empty_cfg, "").unwrap();
    let mut f = fixture_with_env(ConnectEnv {
        ssh_config: Some(empty_cfg),
        known_hosts: Some(srv.known_hosts()),
        use_default_identities: false,
    });
    let work = path(&srv.work());
    let quick = QuickConnect {
        protocol: ProtocolDto::Sftp,
        host: "127.0.0.1".into(),
        port: Some(srv.port),
        user: Some(srv.user()),
        auth: QuickAuth::KeyFile,
        password: None,
        key_path: Some(path(&srv.client_key())),
        remote_dir: Some(work.clone()),
        insecure_tls: false,
        credential: None,
    };

    // Reject: no connection, nothing saved.
    let prompter = ScriptedPrompter::new([PromptAnswer::HostKey {
        decision: HostKeyChoice::Reject,
    }]);
    let e = f
        .svc
        .connect(ConnectRequest::Quick(quick.clone()), prompter)
        .await
        .unwrap_err();
    assert_eq!(e.code, "hostKey");

    // Accept and save.
    let prompter = ScriptedPrompter::new([PromptAnswer::HostKey {
        decision: HostKeyChoice::AcceptAndSave,
    }]);
    let session = f
        .svc
        .connect(ConnectRequest::Quick(quick.clone()), prompter.clone())
        .await
        .unwrap();
    assert!(matches!(
        &prompter.asked()[..],
        [Prompt::HostKey { fingerprint, port, .. }]
            if fingerprint.starts_with("SHA256:") && *port == srv.port
    ));
    assert_eq!(session.protocol, ProtocolDto::Sftp);
    assert!(session.home.ends_with("work"), "{}", session.home);

    // Upload through the transfer engine and list remotely.
    f.write("src/up.txt", "uploaded");
    let id = f
        .svc
        .start_transfer(
            TransferRequest {
                src_session: LOCAL_SESSION.into(),
                dst_session: session.id.clone(),
                sources: vec![f.p("src/up.txt")],
                dest_dir: session.home.clone(),
                options: TransferOptionsDto::default(),
            },
            prompter.clone(),
        )
        .await
        .unwrap();
    assert_eq!(done_counts(&f.wait_done(id).await), (1, 0, 0, false));
    let names: Vec<_> = f
        .svc
        .list_dir(&session.id, &session.home)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names, ["up.txt"]);

    // A saved profile connects without asking again (key is known now).
    f.svc
        .profiles()
        .save(
            None,
            ProfileDto {
                name: "test".into(),
                protocol: ProtocolDto::Sftp,
                host: "127.0.0.1".into(),
                port: Some(srv.port),
                user: Some(srv.user()),
                auth: AuthDto::KeyFile {
                    path: path(&srv.client_key()),
                },
                remote_dir: Some(work),
                group: None,
                credential: None,
                ssh_via: None,
            },
            None,
            None,
        )
        .unwrap();
    let prompter = ScriptedPrompter::new([]);
    let s2 = f
        .svc
        .connect(
            ConnectRequest::Profile {
                name: "test".into(),
            },
            prompter.clone(),
        )
        .await
        .unwrap();
    // Same server and account as the quick connect: that session is reused.
    assert!(prompter.asked().is_empty());
    assert_eq!(s2.id, session.id);
    assert_eq!(
        f.svc.sessions().len(),
        3,
        "local, the fixture's fake remote, one sftp"
    );
    let again = f
        .svc
        .connect(ConnectRequest::Quick(quick.clone()), prompter.clone())
        .await
        .unwrap();
    assert_eq!(again.id, session.id);
    // An ssh_config alias of the same server is only recognised after
    // connecting; the new connection is dropped in favour of the open one.
    std::fs::write(
        srv.dir.path().join("ssh_config"),
        format!(
            "Host box\n HostName 127.0.0.1\n Port {}\n User {}\n",
            srv.port,
            srv.user()
        ),
    )
    .unwrap();
    let mut alias = quick.clone();
    alias.host = "box".into();
    alias.port = None;
    alias.user = None;
    let by_alias = f
        .svc
        .connect(ConnectRequest::Quick(alias.clone()), prompter.clone())
        .await
        .unwrap();
    assert_eq!(by_alias.id, session.id);
    assert_eq!(f.svc.sessions().len(), 3);
    // ... and remembered, so the next attempt does not connect at all
    let again = f
        .svc
        .connect(ConnectRequest::Quick(alias), prompter.clone())
        .await
        .unwrap();
    assert_eq!(again.id, session.id);
    std::fs::write(srv.dir.path().join("ssh_config"), "").unwrap();

    // Once closed, the profile connects on its own.
    f.svc.disconnect(&session.id).unwrap();
    let s2 = f
        .svc
        .connect(
            ConnectRequest::Profile {
                name: "test".into(),
            },
            prompter.clone(),
        )
        .await
        .unwrap();
    assert!(prompter.asked().is_empty());
    assert_eq!(s2.label, "test");
    f.svc.disconnect(&s2.id).unwrap();

    // A shared credential works for a profile and for a quick connect.
    f.svc
        .profiles()
        .save_credential(
            None,
            CredentialDto {
                name: "testkey".into(),
                user: Some(srv.user()),
                auth: AuthDto::KeyFile {
                    path: path(&srv.client_key()),
                },
            },
            None,
        )
        .unwrap();
    f.svc
        .profiles()
        .save(
            None,
            ProfileDto {
                name: "viacred".into(),
                protocol: ProtocolDto::Sftp,
                host: "127.0.0.1".into(),
                port: Some(srv.port),
                user: None,
                auth: AuthDto::Agent,
                remote_dir: None,
                group: None,
                credential: Some("testkey".into()),
                ssh_via: None,
            },
            None,
            None,
        )
        .unwrap();
    let s3 = f
        .svc
        .connect(
            ConnectRequest::Profile {
                name: "viacred".into(),
            },
            prompter.clone(),
        )
        .await
        .unwrap();
    f.svc.disconnect(&s3.id).unwrap();
    let s4 = f
        .svc
        .connect(
            ConnectRequest::Quick(QuickConnect {
                protocol: ProtocolDto::Sftp,
                host: "127.0.0.1".into(),
                port: Some(srv.port),
                user: Some("nobody".into()),
                auth: QuickAuth::Password,
                password: None,
                key_path: None,
                remote_dir: None,
                insecure_tls: false,
                credential: Some("testkey".into()),
            }),
            prompter.clone(),
        )
        .await
        .unwrap();
    assert_eq!(s4.label, format!("{}@127.0.0.1", srv.user()));
    assert!(prompter.asked().is_empty());
    f.svc.disconnect(&s4.id).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn preview_reads_text_and_flags_binary() {
    let f = fixture();
    f.write("src/notes.txt", "hello\nworld\n");
    std::fs::write(f.dir.path().join("src/blob.bin"), [0u8, 1, 2, 3]).unwrap();
    let big = "x".repeat(oxfer_gui::service::PREVIEW_LIMIT + 10);
    f.write("src/big.txt", &big);

    let p = f
        .svc
        .read_preview(&f.remote, &f.p("src/notes.txt"), false)
        .await
        .unwrap();
    assert_eq!(p.content.as_deref(), Some("hello\nworld\n"));
    assert!(!p.binary && !p.truncated);
    assert_eq!(p.size, 12);

    let p = f
        .svc
        .read_preview(&f.remote, &f.p("src/blob.bin"), false)
        .await
        .unwrap();
    assert!(p.binary && p.content.is_none());

    let p = f
        .svc
        .read_preview(&f.remote, &f.p("src/big.txt"), false)
        .await
        .unwrap();
    assert!(p.truncated);
    assert_eq!(p.content.unwrap().len(), oxfer_gui::service::PREVIEW_LIMIT);

    let lines: String = (0..200_000).map(|i| format!("line {i}\n")).collect();
    f.write("src/app.log", &lines);
    let p = f
        .svc
        .read_preview(&f.remote, &f.p("src/app.log"), true)
        .await
        .unwrap();
    let tail = p.content.unwrap();
    assert!(p.truncated && tail.len() <= oxfer_gui::service::PREVIEW_LIMIT);
    assert!(tail.starts_with("line ") && tail.ends_with("line 199999\n"));
    assert!(lines.ends_with(&tail));

    let p = f
        .svc
        .read_preview(&f.remote, &f.p("src/notes.txt"), true)
        .await
        .unwrap();
    assert_eq!(p.content.as_deref(), Some("hello\nworld\n"));
    assert!(!p.truncated);

    let e = f
        .svc
        .read_preview(&f.remote, &f.p("src"), false)
        .await
        .unwrap_err();
    assert_eq!(e.code, "invalid");
}

#[tokio::test(flavor = "multi_thread")]
async fn edited_remote_file_is_uploaded_on_save() {
    let mut f = fixture();
    f.write("dst/conf.ini", "a=1\n");
    let opened: Arc<std::sync::Mutex<Vec<std::path::PathBuf>>> = Arc::default();
    let log = opened.clone();
    f.svc.set_opener(Arc::new(move |p: &Path| {
        log.lock().unwrap().push(p.to_path_buf());
        Ok(())
    }));
    let prompter = ScriptedPrompter::new([]);

    let local = f
        .svc
        .open_in_editor(&f.remote, &f.p("dst/conf.ini"), prompter.clone())
        .await
        .unwrap();
    let local = std::path::PathBuf::from(local);
    assert_ne!(
        local,
        f.dir.path().join("dst/conf.ini"),
        "remote files are copied"
    );
    assert_eq!(std::fs::read_to_string(&local).unwrap(), "a=1\n");
    assert_eq!(
        opened.lock().unwrap().as_slice(),
        std::slice::from_ref(&local)
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(local.parent().unwrap())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    // opening again reuses the copy
    let again = f
        .svc
        .open_in_editor(&f.remote, &f.p("dst/conf.ini"), prompter.clone())
        .await
        .unwrap();
    assert_eq!(std::path::PathBuf::from(again), local);

    // saving uploads through a normal transfer
    std::fs::write(&local, "a=2\nb=3\n").unwrap();
    let id = loop {
        let ev = tokio::time::timeout(Duration::from_secs(10), f.events.recv())
            .await
            .expect("no upload after saving")
            .unwrap();
        if let TransferEvent::Queued { transfer_id, .. } = ev {
            break transfer_id;
        }
    };
    let events = f.wait_done(id).await;
    assert!(
        events.iter().any(|e| matches!(
            e,
            TransferEvent::Done {
                completed: 1,
                failed: 0,
                ..
            }
        )),
        "{events:?}"
    );
    assert_eq!(f.read("dst/conf.ini"), "a=2\nb=3\n");
    assert!(prompter.asked().is_empty());

    // closing the session removes the copy
    f.svc.disconnect(&f.remote).unwrap();
    for _ in 0..50 {
        if !local.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!local.parent().unwrap().exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn local_files_open_in_place() {
    let f = fixture();
    f.write("src/a.txt", "x");
    let opened: Arc<std::sync::Mutex<Vec<std::path::PathBuf>>> = Arc::default();
    let log = opened.clone();
    f.svc.set_opener(Arc::new(move |p: &Path| {
        log.lock().unwrap().push(p.to_path_buf());
        Ok(())
    }));
    let at = f
        .svc
        .open_in_editor(LOCAL_SESSION, &f.p("src/a.txt"), ScriptedPrompter::new([]))
        .await
        .unwrap();
    assert_eq!(at, f.p("src/a.txt"));
    assert_eq!(opened.lock().unwrap()[0], f.dir.path().join("src/a.txt"));
}

/// A VNC server (RFB 3.8, VNC password "secret", an 8x4 screen) that sends one
/// raw 2x1 rectangle to every client that logs in. Returns its port.
async fn fake_vnc_server() -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut s, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let _ = async {
                    s.write_all(b"RFB 003.008\n").await?;
                    let mut v = [0u8; 12];
                    s.read_exact(&mut v).await?;
                    s.write_all(&[1, 2]).await?;
                    s.read_u8().await?;
                    let challenge = [9u8; 16];
                    s.write_all(&challenge).await?;
                    let mut response = [0u8; 16];
                    s.read_exact(&mut response).await?;
                    if response != oxfer_vnc::vnc_auth_response(&challenge, "secret") {
                        s.write_u32(1).await?;
                        s.write_u32(5).await?;
                        s.write_all(b"nope!").await?;
                        return std::io::Result::Ok(());
                    }
                    s.write_u32(0).await?;
                    s.read_u8().await?; // ClientInit
                    s.write_u16(8).await?;
                    s.write_u16(4).await?;
                    s.write_all(&[0u8; 16]).await?;
                    s.write_u32(5).await?;
                    s.write_all(b"fakey").await?;
                    let mut setup = [0u8; 20 + 24 + 10];
                    s.read_exact(&mut setup).await?;
                    let mut update = vec![0u8, 0, 0, 1, 0, 3, 0, 2, 0, 2, 0, 1, 0, 0, 0, 0];
                    update.extend([1, 2, 3, 0, 4, 5, 6, 0]);
                    s.write_all(&update).await?;
                    // Stay until the client goes away.
                    let mut rest = Vec::new();
                    s.read_to_end(&mut rest).await?;
                    Ok(())
                }
                .await;
            });
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread")]
async fn vnc_screen_with_password_prompts() {
    let f = fixture();
    let port = fake_vnc_server().await;
    f.svc
        .profiles()
        .save(
            None,
            ProfileDto {
                name: "desk".into(),
                protocol: ProtocolDto::Vnc,
                host: "127.0.0.1".into(),
                port: Some(port),
                user: None,
                auth: AuthDto::Interactive,
                remote_dir: None,
                group: None,
                credential: None,
                ssh_via: None,
            },
            None,
            None,
        )
        .unwrap();

    let (tx, mut messages) = unbounded_channel::<Vec<u8>>();
    let sink: Arc<dyn oxfer_gui::service::VncSink> = Arc::new(move |m: Vec<u8>| {
        let _ = tx.send(m);
    });
    let password = |p: &str| PromptAnswer::Password {
        value: oxfer_gui::service::SecretString(p.to_string()),
    };
    // A wrong password is asked for again (as a retry), then accepted.
    let prompter = ScriptedPrompter::new([password("wrong"), password("secret")]);
    let req = ConnectRequest::Profile {
        name: "desk".into(),
    };
    let info = f
        .svc
        .vnc_open(1, req, prompter.clone(), sink.clone())
        .await
        .unwrap();
    assert_eq!(
        (
            info.label.as_str(),
            info.width,
            info.height,
            info.name.as_str()
        ),
        ("desk", 8, 4, "fakey")
    );
    assert!(matches!(
        &prompter.asked()[..],
        [
            Prompt::Password { retry: false, .. },
            Prompt::Password { retry: true, .. }
        ]
    ));

    let m = tokio::time::timeout(Duration::from_secs(5), messages.recv())
        .await
        .unwrap()
        .unwrap();
    // tag 1 (rectangle), x=3 y=2 w=2 h=1, little-endian, RGBA
    assert_eq!(m, [1, 3, 0, 2, 0, 2, 0, 1, 0, 1, 2, 3, 255, 4, 5, 6, 255]);

    f.svc.vnc_key(info.id, 0x61, true).unwrap();
    f.svc.vnc_pointer(info.id, 1, 1, 1).unwrap();
    f.svc.vnc_close(info.id).unwrap();
    assert_eq!(f.svc.vnc_close(info.id).unwrap_err().code, "unknownVnc");
    assert_eq!(
        f.svc.vnc_key(info.id, 1, true).unwrap_err().code,
        "unknownVnc"
    );

    // Dismissing the password question cancels; a file session is refused.
    let e = f
        .svc
        .vnc_open(
            2,
            ConnectRequest::Profile {
                name: "desk".into(),
            },
            ScriptedPrompter::new([PromptAnswer::Cancel]),
            sink,
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, "cancelled");
    let e = f
        .svc
        .connect(
            ConnectRequest::Profile {
                name: "desk".into(),
            },
            ScriptedPrompter::new([]),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, "invalid");
}

fn quick(protocol: ProtocolDto, port: u16) -> QuickConnect {
    QuickConnect {
        protocol,
        host: "127.0.0.1".into(),
        port: Some(port),
        user: Some("bob".into()),
        auth: QuickAuth::Password,
        password: Some(oxfer_gui::service::SecretString("p".into())),
        key_path: None,
        remote_dir: None,
        insecure_tls: false,
        credential: None,
    }
}

const SOON: Duration = Duration::from_secs(5);

/// The server accepts the connection but never says anything.
#[tokio::test(flavor = "multi_thread")]
async fn cancel_while_the_server_is_silent() {
    use tokio::io::AsyncReadExt;

    let f = fixture();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();

    for (attempt, protocol) in [
        (1, ProtocolDto::Sftp),
        // The same server again: the cancelled attempt no longer blocks it.
        (2, ProtocolDto::Sftp),
        (3, ProtocolDto::FtpsExplicit),
        (4, ProtocolDto::Vnc),
    ] {
        let svc = f.svc.clone();
        let task = tokio::spawn(async move {
            let req = ConnectRequest::Quick(quick(protocol, port));
            let prompter = ScriptedPrompter::new([]);
            if protocol == ProtocolDto::Vnc {
                let sink = Arc::new(|_: Vec<u8>| {});
                let r = svc.vnc_open(attempt, req, prompter, sink).await;
                r.map(|_| ())
            } else {
                let r = svc.connect_attempt(attempt, req, prompter).await;
                r.map(|_| ())
            }
        });
        let (mut stream, _) = tokio::time::timeout(SOON, listener.accept())
            .await
            .unwrap()
            .unwrap();
        f.svc.cancel_connect(attempt);
        let e = tokio::time::timeout(SOON, task)
            .await
            .expect("cancelling must end the attempt")
            .unwrap()
            .unwrap_err();
        assert_eq!(e.code, "cancelled", "{protocol:?}");
        // The connection is closed (possibly after the client's greeting).
        let mut rest = Vec::new();
        let _ = tokio::time::timeout(SOON, stream.read_to_end(&mut rest))
            .await
            .expect("the connection must be closed");
    }
    // Over or unknown attempts are ignored.
    f.svc.cancel_connect(1);
    f.svc.cancel_connect(99);
    assert_eq!(f.svc.sessions().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_closes_the_host_key_question() {
    let Some(srv) = oxfer_testutil::Server::start("gui-cancel") else {
        eprintln!("skipping: sshd not available");
        return;
    };
    let f = fixture_with_env(ConnectEnv {
        known_hosts: Some(srv.known_hosts()),
        ..ConnectEnv::default()
    });
    let (tx, mut prompts) = unbounded_channel();
    let broker = PromptBroker::new(move |e| {
        let _ = tx.send(e);
    });
    let (svc, prompter) = (f.svc.clone(), broker.clone());
    let req = ConnectRequest::Quick(quick(ProtocolDto::Sftp, srv.port));
    let task = tokio::spawn(async move { svc.connect_attempt(7, req, prompter).await });

    let opened = tokio::time::timeout(SOON, prompts.recv()).await.unwrap();
    let Some(PromptEvent::Open {
        id,
        prompt: Prompt::HostKey { .. },
    }) = opened
    else {
        panic!("expected the host key question, got {opened:?}");
    };
    f.svc.cancel_connect(7);
    let e = tokio::time::timeout(SOON, task)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(e.code, "cancelled");
    let closed = tokio::time::timeout(SOON, prompts.recv()).await.unwrap();
    assert_eq!(closed, Some(PromptEvent::Closed { id }));
    assert_eq!(broker.pending(), 0);
    assert!(!srv.known_hosts().exists(), "the key must not be saved");
}

/// Dragging remote files out: nothing is downloaded until the drop target
/// asks, and then exactly the listed files arrive.
#[tokio::test(flavor = "multi_thread")]
async fn dragged_remote_files_are_downloaded_on_drop() {
    let mut f = fixture();
    f.write("src/one.txt", "one");
    f.write("src/sub/two.txt", "two");
    let paths = [f.p("src/one.txt"), f.p("src/sub")];
    let payload = f
        .svc
        .drag_payload(&f.remote, &paths, Arc::new(ScriptedPrompter::default()))
        .await
        .unwrap();
    let Payload::Promise(promise) = payload else {
        panic!("remote files must be promised");
    };
    assert!(f.events.try_recv().is_err());

    let target = f.dir.path().join("dst");
    let into = target.clone();
    let tree = tokio::task::spawn_blocking(move || {
        let tree = promise.tree().unwrap();
        promise.fetch(&[0, 1], &into).unwrap();
        tree
    })
    .await
    .unwrap();
    let listed: Vec<(String, bool, u64)> = tree
        .iter()
        .map(|e| (e.path.join("/"), e.is_dir, e.size))
        .collect();
    assert_eq!(
        listed,
        [
            ("one.txt".to_string(), false, 3),
            ("sub".to_string(), true, 0),
            ("sub/two.txt".to_string(), false, 3),
        ]
    );
    assert_eq!(f.read("dst/one.txt"), "one");
    assert_eq!(f.read("dst/sub/two.txt"), "two");

    // Retrying would write into a folder that only existed for the drag.
    f.wait_done(1).await;
    let retry = f
        .svc
        .retry_transfer(1, Arc::new(ScriptedPrompter::default()))
        .await;
    assert!(retry.is_err());
}

#[tokio::test]
async fn dragged_local_files_are_handed_over_as_they_are() {
    let f = fixture();
    let paths = [f.p("src")];
    let payload = f
        .svc
        .drag_payload(LOCAL_SESSION, &paths, Arc::new(ScriptedPrompter::default()))
        .await
        .unwrap();
    assert!(matches!(payload, Payload::Files(p) if p == [f.dir.path().join("src")]));
}

/// Forwards to `target` until told to drop every open connection.
async fn droppable_proxy(target: u16) -> (u16, tokio::sync::broadcast::Sender<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (drop_all, _) = tokio::sync::broadcast::channel(1);
    let drops = drop_all.clone();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let mut dropped = drops.subscribe();
            tokio::spawn(async move {
                let mut server = tokio::net::TcpStream::connect(("127.0.0.1", target))
                    .await
                    .unwrap();
                tokio::select! {
                    _ = tokio::io::copy_bidirectional(&mut client, &mut server) => {}
                    _ = dropped.recv() => {}
                }
            });
        }
    });
    (port, drop_all)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_connection_is_opened_again() {
    let srv = server!("gui-reconnect");
    let empty_cfg = srv.dir.path().join("ssh_config");
    std::fs::write(&empty_cfg, "").unwrap();
    let f = fixture_with_env(ConnectEnv {
        ssh_config: Some(empty_cfg),
        known_hosts: Some(srv.known_hosts()),
        use_default_identities: false,
    });
    let (port, drop_all) = droppable_proxy(srv.port).await;
    let quick = QuickConnect {
        protocol: ProtocolDto::Sftp,
        host: "127.0.0.1".into(),
        port: Some(port),
        user: Some(srv.user()),
        auth: QuickAuth::KeyFile,
        password: None,
        key_path: Some(path(&srv.client_key())),
        remote_dir: None,
        insecure_tls: false,
        credential: None,
    };
    let prompter = ScriptedPrompter::new([PromptAnswer::HostKey {
        decision: HostKeyChoice::AcceptAndSave,
    }]);
    let session = f
        .svc
        .connect(ConnectRequest::Quick(quick.clone()), prompter.clone())
        .await
        .unwrap();
    let dir = path(srv.work().as_path());
    f.svc.list_dir(&session.id, &dir).await.unwrap();

    // A file operation reconnects on its own.
    drop_all.send(()).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    f.svc.list_dir(&session.id, &dir).await.unwrap();

    // So does connecting again, which keeps the session.
    drop_all.send(()).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let again = f
        .svc
        .connect(ConnectRequest::Quick(quick), prompter)
        .await
        .unwrap();
    assert_eq!(again.id, session.id);
    f.svc.list_dir(&session.id, &dir).await.unwrap();
}

fn profile(name: &str, protocol: ProtocolDto, port: u16, auth: AuthDto) -> ProfileDto {
    ProfileDto {
        name: name.into(),
        protocol,
        host: "127.0.0.1".into(),
        port: Some(port),
        user: None,
        auth,
        remote_dir: None,
        group: None,
        credential: None,
        ssh_via: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn vnc_and_tunnels_go_through_an_ssh_profile() {
    let Some(srv) = oxfer_testutil::Server::start("gui-tunnel") else {
        eprintln!("skipping: sshd not available");
        return;
    };
    let f = fixture_with_env(ConnectEnv {
        known_hosts: Some(srv.known_hosts()),
        ssh_config: Some(srv.dir.path().join("no-config")),
        ..ConnectEnv::default()
    });
    let mut server = profile(
        "server",
        ProtocolDto::Sftp,
        srv.port,
        AuthDto::KeyFile {
            path: path(&srv.client_key()),
        },
    );
    server.user = Some(srv.user());
    let profiles = f.svc.profiles();
    profiles.save(None, server.clone(), None, None).unwrap();
    let vnc_port = fake_vnc_server().await;
    let mut screen = profile("screen", ProtocolDto::Vnc, vnc_port, AuthDto::Password);
    screen.ssh_via = Some("server".into());
    profiles
        .save(None, screen, Some(SecretString("secret".into())), None)
        .unwrap();

    // Renaming the SSH profile keeps the screen pointing at it.
    server.name = "box".into();
    profiles.save(Some("server"), server, None, None).unwrap();
    let saved = profiles.list().unwrap();
    let screen = saved.iter().find(|p| p.name == "screen").unwrap();
    assert_eq!(screen.ssh_via.as_deref(), Some("box"));

    let prompter = ScriptedPrompter::new([PromptAnswer::HostKey {
        decision: HostKeyChoice::AcceptAndSave,
    }]);
    let sink: Arc<dyn oxfer_gui::service::VncSink> = Arc::new(|_: Vec<u8>| {});
    let request = ConnectRequest::Profile {
        name: "screen".into(),
    };
    let info = f
        .svc
        .vnc_open(1, request, prompter.clone(), sink)
        .await
        .unwrap();
    assert!(matches!(&prompter.asked()[..], [Prompt::HostKey { .. }]));
    f.svc.vnc_close(info.id).unwrap();

    let request = TunnelRequest {
        profile: "box".into(),
        local_port: None,
        host: "127.0.0.1".into(),
        port: srv.port,
    };
    let tunnel = f
        .svc
        .tunnel_open(2, request.clone(), ScriptedPrompter::new([]))
        .await
        .unwrap();
    let mut through = tokio::net::TcpStream::connect(("127.0.0.1", tunnel.local_port))
        .await
        .unwrap();
    let mut banner = [0; 4];
    tokio::io::AsyncReadExt::read_exact(&mut through, &mut banner)
        .await
        .unwrap();
    assert_eq!(&banner, b"SSH-");
    assert_eq!(f.svc.tunnels(), std::slice::from_ref(&tunnel));

    // The port is taken: reported before signing in.
    let busy = TunnelRequest {
        local_port: Some(tunnel.local_port),
        ..request
    };
    let e = f
        .svc
        .tunnel_open(3, busy, ScriptedPrompter::new([]))
        .await
        .unwrap_err();
    assert_eq!(e.code, "io");

    f.svc.tunnel_close(tunnel.id);
    assert!(f.svc.tunnels().is_empty());
}
