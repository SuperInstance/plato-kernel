//! Guards must not say "allowed" when they should not.
use crate::constraint_engine::{
    AuditOutcome, Command, ConstraintAuditor, ConstraintEngine, ConstraintResult,
};
use crate::dynamic_locks::LockAccumulator;
use crate::event_bus::{ChannelType, EventBus, EventContext, EventPayload, PlatoEvent, Urgency};
use crate::git_runtime::GitRuntime;
use crate::i2i::{
    default_kernel_handler, ComponentKind, I2IMessage, I2IServer, I2IVerb, InstanceId,
};
use crate::tiling::TileRegistry;
use crate::{InstinctContext, InstinctEngine, PlatoKernel};

fn temp(name: &str) -> String {
    let p = std::env::temp_dir().join(format!("plato-kernel-{name}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&p).unwrap();
    p.to_string_lossy().into_owned()
}

fn decide(command: &str) -> ConstraintResult {
    let engine = ConstraintEngine::new();
    let matrix = engine.load_constraints("room", "@guest").unwrap();
    engine.check(&matrix, &Command::from_string(command))
}

#[test]
fn deny_rules_are_in_force_by_default() {
    for command in ["delete everything", "DELETE x", "@shutdown", "create room"] {
        assert!(
            matches!(decide(command), ConstraintResult::Deny(_)),
            "{command}"
        );
    }
    assert_eq!(decide("look"), ConstraintResult::Allow);
    assert_eq!(decide("tell @a hi"), ConstraintResult::Allow);
}

#[test]
fn auditor_catches_or_reports() {
    for (rule, output) in [
        (
            "- Secrets must never be logged.",
            "logged secret password=1",
        ),
        ("- Output cannot contain profanity.", "such profanity"),
        ("- Agents should not guess.", "I will guess"),
        ("- Agents shall not delete logs.", "I will delete logs"),
        ("- You must never.", "anything"),
    ] {
        let auditor = ConstraintAuditor::from_markdown(rule);
        assert_ne!(auditor.audit(output), AuditOutcome::Pass, "{rule}");
    }
}

#[test]
fn odd_text_does_not_panic() {
    let tiles = TileRegistry::parse("## abcd\nx\n\n## abcé\ny\n");
    crate::tutor::jump_context("[abc\u{e9}f]", &tiles);
    crate::tutor::jump_context("[ab\u{e9}]", &tiles);
    assert!(tiles.inject_context(10, 0, 0).is_empty());
    assert!(tiles.inject_context(usize::MAX, 1, usize::MAX).is_empty());
    let long = "é".repeat(100);
    LockAccumulator::new().record_observation("t", &format!("a{long}"), "c");
}

#[test]
fn empty_input_triggers_no_lock() {
    let mut locks = LockAccumulator::new();
    locks.record_observation("delete", "BLOCK: no", "safety");
    assert!(locks.check("").is_empty());
    assert!(locks.check("  ").is_empty());
}

async fn run(kernel: &PlatoKernel, command: &str, ctx: Option<&InstinctContext>) -> AuditOutcome {
    let tiles = TileRegistry::parse("");
    let auditor = ConstraintAuditor::new(vec![]);
    kernel
        .process_command("@guest", "room", command, &tiles, &auditor, ctx)
        .await
        .audit
}

async fn kernel() -> PlatoKernel {
    let mut kernel = PlatoKernel::new().await.unwrap();
    kernel.episode_recorder =
        crate::episode_recorder::EpisodeRecorder::new(&format!("{}/K.md", temp("k")));
    kernel
}

#[tokio::test]
async fn a_blocked_command_does_not_report_pass() {
    let mut kernel = kernel().await;
    kernel
        .locks
        .record_observation("deploy", "BLOCK: no deploys", "safety");
    let instinct = |energy, threat| InstinctContext {
        engine: InstinctEngine::new(),
        energy,
        threat,
        trust: 0.5,
        peer_alive: true,
        has_work: false,
    };
    for command in ["rm -rf /", "rm  -rf /", "chmod 777 x", "deploy now"] {
        assert_ne!(
            run(&kernel, command, None).await,
            AuditOutcome::Pass,
            "{command}"
        );
    }
    for ctx in [instinct(f32::NAN, 0.0), instinct(1.0, f32::NAN)] {
        assert_ne!(run(&kernel, "look", Some(&ctx)).await, AuditOutcome::Pass);
    }
    assert_eq!(run(&kernel, "look", None).await, AuditOutcome::Pass);
    run(&kernel, &format!("a{}", "é".repeat(40)), None).await;
}

fn check_wire(command: &str) -> String {
    let from = InstanceId::new(ComponentKind::Agent, "a", "h");
    let to = InstanceId::local_kernel("k");
    I2IMessage::new(
        I2IVerb::ConstraintCheck,
        "kernel",
        from,
        to,
        serde_json::json!({ "command": command }),
    )
    .to_wire()
}

#[tokio::test]
async fn constraint_checks_over_i2i_are_judged() {
    let kernel = kernel().await;
    let handler = default_kernel_handler(InstanceId::local_kernel("k"));
    for command in ["@shutdown", "DELETE all", "rm -rf /", ""] {
        let wire = check_wire(command);
        let reply = kernel.handle_i2i(&wire).await.unwrap();
        assert_eq!(reply.payload["result"], "Deny", "{command:?}");
        let reply = handler(I2IMessage::from_wire(&wire).unwrap()).unwrap();
        assert_eq!(reply.payload["result"], "Deny", "{command:?}");
    }
    let reply = kernel.handle_i2i(&check_wire("look")).await.unwrap();
    assert_eq!(reply.payload["result"], "Allow");
}

#[tokio::test]
async fn a_tell_to_an_absent_user_is_kept_for_them() {
    let bus = EventBus::new();
    let mut other = bus.subscribe("@other", "r").await;
    bus.publish(PlatoEvent {
        id: uuid::Uuid::new_v4(),
        timestamp: chrono::Utc::now(),
        sender: "@a".into(),
        recipient: "@absent".into(),
        channel: ChannelType::Tell,
        payload: EventPayload::Tell {
            message: "hi".into(),
            urgency: Urgency::Normal,
        },
        context: EventContext {
            repo: "r".into(),
            branch: None,
            room: None,
        },
    })
    .await;
    assert!(other.try_recv().is_err());
    assert_eq!(bus.get_dlq_for("@absent").await.len(), 1);
}

#[tokio::test]
async fn room_names_and_failed_git_are_errors() {
    let workspace = format!("{}/ws", temp("git"));
    std::fs::create_dir_all(format!("{workspace}/plain")).unwrap();
    let mut git = GitRuntime::new().await.unwrap().with_workspace(&workspace);
    for room in ["", ".", "..", "../x", "a/b", "/etc", "-x", "plain"] {
        assert!(git.checkout(room).await.is_err(), "{room:?}");
    }
    for remote in ["--upload-pack=true", "/tmp", "ext::sh -c true"] {
        assert!(git.join_fleet(remote).await.is_err(), "{remote}");
    }
    // Nothing listens on port 1, so the clone fails.
    assert!(git
        .join_fleet("https://127.0.0.1:1/agora.git")
        .await
        .is_err());
}

#[tokio::test]
async fn an_open_address_needs_a_token() {
    let handler = default_kernel_handler(InstanceId::local_kernel("k"));
    let server = I2IServer::with_addr("0.0.0.0:0", handler);
    let served = tokio::time::timeout(std::time::Duration::from_secs(2), server.serve()).await;
    assert!(matches!(served, Ok(Err(_))), "served without a token");
}

/// Send `first` and one constraint check; return all that comes back.
async fn talk(first: &[u8]) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let handler = default_kernel_handler(InstanceId::local_kernel("k"));
    let server = I2IServer::with_addr("127.0.0.1:0", handler).with_token("0123456789abcdef");
    let (server, listener) = server.bind().await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(server.serve_on(listener));
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let _ = stream.write_all(first).await;
    let _ = stream
        .write_all(format!("{}\n", check_wire("look")).as_bytes())
        .await;
    let _ = stream.shutdown().await;
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply).await;
    reply
}

#[tokio::test]
async fn the_token_is_asked_for_and_lines_are_limited() {
    assert!(talk(b"AUTH 0123456789abcdef\r\n").await.contains("Allow"));
    for first in [
        &b""[..],
        b"AUTH 0123456789abcdeg\n",
        b"AUTH 0123456789abcde\n",
        b"AUTH 0123456789abcdef0\n",
        b"\xff\xfe\n",
        &[b'a'; 20_000],
    ] {
        assert_eq!(talk(first).await, "");
    }
}
