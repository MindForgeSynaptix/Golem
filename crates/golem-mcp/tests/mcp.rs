//! Integrační testy MCP: klient proti serveru bez SDK (starší protokol) a round-trip
//! klient ↔ `GolemMcpServer` (policy, audit).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use golem_mcp::{McpConfig, McpHub};
use golem_tools::{ToolContext, ToolRegistry};
use golem_types::{Decision, Risk};
use rmcp::ServiceExt;
use rmcp::model::CallToolRequestParams;

fn fixture_config(extra: &str) -> McpConfig {
    let script = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/echo_server.py"
    ));
    let src = format!(
        r#"{{"mcpServers": {{
            "echo": {{"command": "python", "args": ["-I", {:?}], "timeout_s": 2 {extra}}},
            "off": {{"command": "nonexistent-binary-xyz", "enabled": false}}
        }}}}"#,
        script.to_string_lossy().replace('\\', "/")
    );
    McpConfig::from_json(&src).unwrap()
}

#[tokio::test]
async fn client_against_plain_jsonrpc_server() {
    let cwd = std::env::temp_dir();
    let (hub, warnings) = McpHub::connect(
        fixture_config("").sorted(),
        &[],
        &cwd,
        Duration::from_secs(20),
    )
    .await;
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(hub.connections.len(), 1, "vypnutý server se nespouští");
    let tools = hub.tools();
    let names: Vec<String> = tools.iter().map(|t| t.spec().name.clone()).collect();
    assert_eq!(
        names,
        ["mcp__echo__echo", "mcp__echo__fail", "mcp__echo__slow"]
    );
    let echo = &tools[0];
    assert!(!echo.spec().read_only, "readOnlyHint serveru se nevěří");
    assert!(echo.spec().taints_context);
    assert!(
        echo.spec()
            .description
            .contains("externí MCP server `echo`")
    );
    let mut ctx = ToolContext::new(&cwd);
    let out = echo
        .run(serde_json::json!({"text": "ahoj ěščř"}), &mut ctx)
        .await
        .unwrap();
    assert!(out.ok);
    assert!(out.tainted, "výstup MCP je nedůvěryhodný");
    assert_eq!(out.as_text(), "echo: ahoj ěščř");
    // obrázek jen modelu, který vidí
    let args = serde_json::json!({"text": "a", "image": true});
    let out = echo.run(args.clone(), &mut ctx).await.unwrap();
    assert_eq!(out.content.len(), 1);
    assert!(out.as_text().contains("1 z 1 obrázků nevidíš"), "{}", out.as_text());
    let blobs = std::env::temp_dir().join(format!("golem-mcp-{}", std::process::id()));
    ctx.vision = Some(blobs.clone());
    let out = echo.run(args, &mut ctx).await.unwrap();
    let golem_types::ContentPart::Image { blob, mime } = &out.content[1] else {
        panic!("{:?}", out.content)
    };
    assert_eq!(mime, "image/png");
    assert!(!out.as_text().contains("nevidíš"));
    assert_eq!(golem_tools::checkpoint::get_blob(&blobs, blob).unwrap(), b"png");
    std::fs::remove_dir_all(blobs).unwrap();
    let out = tools[1].run(serde_json::json!({}), &mut ctx).await.unwrap();
    assert!(!out.ok);
    assert_eq!(out.as_text(), "něco selhalo");
    // timeout volání (timeout_s = 2)
    let t0 = std::time::Instant::now();
    let out = tools[2]
        .run(serde_json::json!({"s": 5}), &mut ctx)
        .await
        .unwrap();
    assert!(
        !out.ok && out.as_text().contains("neodpověděl do 2 s"),
        "{}",
        out.as_text()
    );
    assert!(t0.elapsed() < Duration::from_secs(4));
    // argumenty musí být objekt
    assert!(echo.run(serde_json::json!([1]), &mut ctx).await.is_err());
}

#[tokio::test]
async fn failing_server_is_a_warning() {
    let src = r#"{"mcpServers": {"bad": {"command": "nonexistent-binary-xyz"},
                                  "dies": {"command": "python", "args": ["-c", "import sys; sys.stderr.write('konec hned\\n')"]}}}"#;
    let cfg = McpConfig::from_json(src).unwrap();
    let (hub, warnings) = McpHub::connect(
        cfg.sorted(),
        &[],
        &std::env::temp_dir(),
        Duration::from_secs(10),
    )
    .await;
    assert!(hub.is_empty());
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("MCP server bad: nejde spustit")),
        "{warnings:?}"
    );
    assert!(
        warnings.iter().any(|w| w.contains("MCP server dies")),
        "{warnings:?}"
    );
}

#[tokio::test]
async fn golem_server_round_trip_with_policy() {
    let dir = std::env::temp_dir().join(format!("golem-mcp-srv-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.txt"), "obsah souboru").unwrap();
    let calls: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = calls.clone();
    // read povolen, write vyžaduje schválení, shell zakázán
    let gate: golem_mcp::server::Gate = Arc::new(|tool, _| match tool {
        "read" => Decision::Allow,
        "write" => Decision::Ask {
            reason: "test".into(),
            risk: Risk::Medium,
        },
        _ => Decision::Deny {
            reason: "zakázáno testem".into(),
        },
    });
    let on_call: golem_mcp::server::OnCall = Arc::new(move |tool, _, d, ok| {
        log.lock()
            .unwrap()
            .push(format!("{tool}:{}:{ok:?}", matches!(d, Decision::Allow)));
    });
    let server = golem_mcp::server::GolemMcpServer::new(
        ToolRegistry::core(),
        ToolContext::new(&dir),
        gate,
        Some(on_call),
    );
    let (a, b) = tokio::io::duplex(1 << 16);
    let srv = tokio::spawn(async move {
        let running = server.serve(a).await.unwrap();
        let _ = running.waiting().await;
    });
    let client = ().serve(b).await.unwrap();
    let tools = client.list_all_tools().await.unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
    for n in ["read", "write", "shell", "grep"] {
        assert!(names.contains(&n), "{names:?}");
    }
    let call = |name: &str, args: serde_json::Value| {
        let p = CallToolRequestParams::new(name.to_string())
            .with_arguments(args.as_object().unwrap().clone());
        client.call_tool(p)
    };
    let r = call("read", serde_json::json!({"path": "a.txt"}))
        .await
        .unwrap();
    assert_ne!(r.is_error, Some(true));
    assert!(golem_mcp::client::result_text(&r).contains("obsah souboru"));
    let r = call(
        "write",
        serde_json::json!({"path": "b.txt", "content": "x"}),
    )
    .await
    .unwrap();
    assert_eq!(r.is_error, Some(true));
    assert!(golem_mcp::client::result_text(&r).contains("vyžaduje schválení"));
    assert!(!dir.join("b.txt").exists());
    let r = call("shell", serde_json::json!({"command": "echo hi"}))
        .await
        .unwrap();
    assert_eq!(r.is_error, Some(true));
    assert!(golem_mcp::client::result_text(&r).contains("zakázáno testem"));
    assert_eq!(
        *calls.lock().unwrap(),
        [
            "read:true:Some(true)",
            "write:false:None",
            "shell:false:None"
        ]
    );
    drop(client);
    let _ = tokio::time::timeout(Duration::from_secs(5), srv).await;
    let _ = std::fs::remove_dir_all(&dir);
}
