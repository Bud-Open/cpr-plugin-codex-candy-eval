//! 验证真实插件进程与目标宿主的握手，以及拒绝不支持的协议版本

use gateway_plugin_sdk::client::{read_frame, write_frame};
use gateway_plugin_sdk::{Frame, Handshake, Message};
use std::{process::Stdio, time::Duration};
use tokio::process::{Child, Command};
use tokio::time::timeout;

async fn send_hello(protocol_version: u32) -> Child {
    let mut child = Command::new(env!("CARGO_BIN_EXE_codex-proxy-plugin-candy-eval"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn plugin binary");
    let handshake = Handshake {
        protocol_version,
        artifact_sha256: "test_digest".into(),
        plugin_id: "nmbb.codex-candy-eval".into(),
        instance_id: "test_instance".into(),
        generation: 1,
        incarnation: "test_incarnation".into(),
        configuration: serde_json::json!({}),
        contributes: codex_proxy_plugin_candy_eval::manifest()
            .unwrap()
            .contributes,
    };
    let hello = Frame::control(Message::Hello { handshake });
    write_frame(child.stdin.as_mut().unwrap(), &hello)
        .await
        .expect("write hello frame");
    child
}

#[tokio::test]
async fn accepts_rpc_v9() {
    let mut child = send_hello(9).await;
    let reply = timeout(
        Duration::from_secs(8),
        read_frame(child.stdout.as_mut().unwrap()),
    )
    .await
    .expect("handshake deadline")
    .expect("read reply frame");
    let Message::Ready {
        protocol_version,
        incarnation,
        ..
    } = reply.message
    else {
        panic!("expected Ready");
    };
    assert_eq!(protocol_version, 9);
    assert_eq!(incarnation, "test_incarnation");
    child.kill().await.unwrap();
}

#[tokio::test]
async fn rejects_hello_declaring_rpc_v7() {
    let child = send_hello(7).await;
    let output = timeout(Duration::from_secs(8), child.wait_with_output())
        .await
        .expect("incompatible handshake deadline")
        .unwrap();
    assert!(!output.status.success());
    assert!(
        output.stdout.is_empty(),
        "incompatible host received a reply"
    );
}
