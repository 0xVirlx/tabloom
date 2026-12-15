//! Capture tools against a scripted CDP connection: cross-session requests, closed tabs, console filtering.

use serde_json::{Value, json};

use crate::testing::{FakeCdp, call, context, settle};

fn tool(name: &str) -> std::sync::Arc<dyn tabloom_core::Tool> {
    crate::tools().into_iter().find(|tool| tool.spec().name == name).unwrap()
}

fn private_root(name: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("tabloom-capture-unit-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    std::fs::canonicalize(root).unwrap()
}

#[tokio::test]
async fn out_of_process_iframe_documents_complete_across_sessions() {
    let cdp = FakeCdp::new();
    cdp.reply("Network.getResponseBody", json!({ "body": "{\"ok\":true}", "base64Encoded": false }));
    let ctx = context(cdp.clone(), vec![]);
    let network = tool("network");
    let (error, _) = call(&ctx, network.as_ref(), json!({ "action": "start", "bodies": true })).await;
    assert!(!error);
    // The iframe's document is requested on the parent's session and answered on the iframe's own session.
    cdp.emit(
        "Network.requestWillBeSent",
        json!({ "requestId": "LOADER1", "type": "Document", "request": { "url": "https://other.test/frame", "method": "GET", "headers": {} } }),
        None,
    );
    cdp.emit(
        "Target.attachedToTarget",
        json!({ "sessionId": "child", "targetInfo": { "type": "iframe", "url": "https://other.test/frame" } }),
        None,
    );
    let html = json!({ "status": 200, "statusText": "OK", "headers": { "content-type": "text/html" }, "mimeType": "text/html" });
    cdp.emit("Network.responseReceived", json!({ "requestId": "LOADER1", "response": html }), Some("child"));
    cdp.emit("Network.dataReceived", json!({ "requestId": "LOADER1", "dataLength": 1234 }), Some("child"));
    cdp.emit("Network.loadingFinished", json!({ "requestId": "LOADER1", "encodedDataLength": 900 }), Some("child"));
    // A JSON request inside the iframe: its body is fetched from the iframe's session.
    cdp.emit(
        "Network.requestWillBeSent",
        json!({ "requestId": "7.1", "type": "Fetch", "request": { "url": "https://other.test/api", "method": "GET", "headers": {} } }),
        Some("child"),
    );
    let api = json!({ "status": 200, "statusText": "OK", "headers": { "content-type": "application/json" }, "mimeType": "application/json" });
    cdp.emit("Network.responseReceived", json!({ "requestId": "7.1", "response": api }), Some("child"));
    cdp.emit("Network.loadingFinished", json!({ "requestId": "7.1" }), Some("child"));
    settle().await;
    let (error, status) = call(&ctx, network.as_ref(), json!({ "action": "status" })).await;
    assert!(!error);
    assert_eq!(status["pendingCount"], json!(0), "{status}");
    let (error, stopped) = call(&ctx, network.as_ref(), json!({ "action": "stop" })).await;
    assert!(!error, "{stopped}");
    let exchanges = stopped["exchanges"].as_array().unwrap();
    assert_eq!(exchanges.len(), 2, "{stopped}");
    let document = &exchanges[0];
    assert_eq!(document["response"]["status"], json!(200), "{document}");
    assert!(document.get("failure").is_none(), "{document}");
    // HTML isn't returned, so it is never fetched and doesn't count against the body budget.
    assert_eq!(document["response"]["body"]["size"], json!(1234));
    assert_eq!(document["response"]["body"]["truncated"], json!(false));
    assert!(document["response"]["body"]["omitted"].as_str().unwrap().starts_with("not returned"));
    assert_eq!(exchanges[1]["response"]["body"]["text"], json!("{\"ok\":true}"));
    let fetched = cdp.calls("Network.getResponseBody");
    assert_eq!(fetched.len(), 1, "{fetched:?}");
    assert_eq!(fetched[0].1.as_deref(), Some("child"));
    assert_eq!(stopped["capturedBodyBytes"], json!(11));
    assert_eq!(cdp.calls("Network.enable").iter().filter(|(_, session)| session.as_deref() == Some("child")).count(), 1);
}

/// Through chrome.debugger an iframe's session attaches without waiting for the debugger, so its loadingFinished (and
/// sometimes its responseReceived) is lost before Network is enabled there. The document still completes, with the
/// status from the parent's responseReceived or the raw headers (ExtraInfo).
#[tokio::test]
async fn iframe_documents_complete_when_their_own_events_are_lost() {
    let cdp = FakeCdp::new();
    let ctx = context(cdp.clone(), vec![]);
    let network = tool("network");
    assert!(!call(&ctx, network.as_ref(), json!({ "action": "start" })).await.0);
    let request = |id: &str, frame: &str, url: &str| {
        json!({ "requestId": id, "frameId": frame, "type": "Document", "request": { "url": url, "method": "GET", "headers": {} } })
    };
    // Seen on the parent: the request and its response, then the iframe attaches and nothing more arrives.
    cdp.emit("Network.requestWillBeSent", request("L1", "F1", "https://a.test/frame"), None);
    let html = json!({ "status": 200, "statusText": "OK", "headers": { "content-type": "text/html" }, "mimeType": "text/html" });
    cdp.emit("Network.responseReceived", json!({ "requestId": "L1", "response": html }), None);
    cdp.emit("Target.attachedToTarget", json!({ "sessionId": "s1", "targetInfo": { "targetId": "F1", "type": "iframe" } }), None);
    // Only the raw headers: the capture stops before the grace period is over.
    cdp.emit("Network.requestWillBeSent", request("L2", "F2", "https://b.test/frame?name=sandboxed"), None);
    cdp.emit(
        "Network.responseReceivedExtraInfo",
        json!({ "requestId": "L2", "statusCode": 404, "headers": { "content-type": "text/html; charset=utf-8" } }),
        Some("s2"),
    );
    cdp.emit("Target.attachedToTarget", json!({ "sessionId": "s2", "targetInfo": { "targetId": "F2", "type": "iframe" } }), None);
    settle().await;
    tokio::time::sleep(std::time::Duration::from_millis(1_200)).await;
    let (_, status) = call(&ctx, network.as_ref(), json!({ "action": "status" })).await;
    assert_eq!(status["pendingCount"], json!(0), "{status}");
    let (_, stopped) = call(&ctx, network.as_ref(), json!({ "action": "stop" })).await;
    let exchanges = stopped["exchanges"].as_array().unwrap();
    assert_eq!(exchanges.len(), 2, "{stopped}");
    assert_eq!(exchanges[0]["response"]["status"], json!(200), "{stopped}");
    assert_eq!(exchanges[1]["response"]["status"], json!(404), "{stopped}");
    assert!(exchanges.iter().all(|exchange| exchange.get("failure").is_none()), "{stopped}");
    // At stop, before the grace period, a committed iframe document with a known status completes too.
    assert!(!call(&ctx, network.as_ref(), json!({ "action": "start" })).await.0);
    cdp.emit("Network.requestWillBeSent", request("L3", "F3", "https://c.test/"), None);
    cdp.emit("Network.responseReceivedExtraInfo", json!({ "requestId": "L3", "statusCode": 200, "headers": {} }), None);
    cdp.emit("Target.attachedToTarget", json!({ "sessionId": "s3", "targetInfo": { "targetId": "F3", "type": "iframe" } }), None);
    settle().await;
    let (_, stopped) = call(&ctx, network.as_ref(), json!({ "action": "stop" })).await;
    assert_eq!(stopped["exchanges"][0]["response"]["status"], json!(200), "{stopped}");
}

#[tokio::test]
async fn captures_end_when_their_tab_closes() {
    let cdp = FakeCdp::new();
    let root = private_root("closed");
    let ctx = context(cdp.clone(), vec![root.clone()]);
    let (network, console, recording) = (tool("network"), tool("console"), tool("recording"));
    assert!(!call(&ctx, network.as_ref(), json!({ "action": "start" })).await.0);
    assert!(!call(&ctx, console.as_ref(), json!({ "action": "start" })).await.0);
    let (error, started) = call(&ctx, recording.as_ref(), json!({ "action": "start", "path": "rec/x.mkv" })).await;
    assert!(!error, "{started}");
    assert!(root.join("rec").is_dir());
    cdp.emit(
        "Network.requestWillBeSent",
        json!({ "requestId": "1", "type": "XHR", "request": { "url": "https://a.test/", "method": "GET", "headers": {} } }),
        None,
    );
    settle().await;
    cdp.close();
    settle().await;
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    let (_, status) = call(&ctx, network.as_ref(), json!({ "action": "status" })).await;
    assert_eq!(status["active"], json!(false), "{status}");
    assert!(status["ended"].as_str().unwrap().contains("tab closed"), "{status}");
    let (error, stopped) = call(&ctx, network.as_ref(), json!({ "action": "stop" })).await;
    assert!(!error, "{stopped}");
    assert!(stopped["endedBecause"].as_str().unwrap().contains("tab closed"));
    assert_eq!(stopped["exchanges"][0]["failure"].as_str().map(|f| f.contains("tab closed")), Some(true), "{stopped}");

    let (error, read) = call(&ctx, console.as_ref(), json!({ "action": "read" })).await;
    assert!(!error, "{read}");
    assert!(read["ended"].as_str().unwrap().contains("tab closed"), "{read}");

    let (_, status) = call(&ctx, recording.as_ref(), json!({ "action": "status" })).await;
    assert!(status["endedBecause"].as_str().unwrap().contains("tab closed"), "{status}");
    // No frame was ever captured: the partial file and the folder made for it are gone.
    assert!(!root.join("rec").exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn recording_cancel_removes_the_folder_it_made() {
    let cdp = FakeCdp::new();
    let root = private_root("cancel");
    let ctx = context(cdp.clone(), vec![root.clone()]);
    let recording = tool("recording");
    let (error, started) = call(&ctx, recording.as_ref(), json!({ "action": "start", "path": "a/b/x.mkv" })).await;
    assert!(!error, "{started}");
    assert_eq!(started["width"], json!(1280));
    assert!(root.join("a/b").is_dir());
    let (_, cancelled) = call(&ctx, recording.as_ref(), json!({ "action": "cancel" })).await;
    assert_eq!(cancelled["cancelled"], json!(true));
    assert!(!root.join("a").exists());
    std::fs::remove_dir_all(root).unwrap();
}

fn log(text: &str, context: i64) -> Value {
    json!({ "type": "log", "args": [{ "type": "string", "value": text }], "executionContextId": context })
}

#[tokio::test]
async fn console_reads_clear_only_what_they_return() {
    let cdp = FakeCdp::new();
    let ctx = context(cdp.clone(), vec![]);
    let console = tool("console");
    assert!(!call(&ctx, console.as_ref(), json!({ "action": "start" })).await.0);
    // tabloom's own isolated world: its messages are left out.
    cdp.emit("Runtime.executionContextCreated", json!({ "context": { "id": 5, "auxData": { "isDefault": false, "type": "isolated" } } }), None);
    cdp.emit("Runtime.consoleAPICalled", log("tabloom internal", 5), None);
    cdp.emit("Runtime.consoleAPICalled", log("first", 1), None);
    cdp.emit(
        "Runtime.consoleAPICalled",
        json!({ "type": "error", "args": [{ "type": "string", "value": "bad" }], "executionContextId": 1 }),
        None,
    );
    cdp.emit(
        "Log.entryAdded",
        json!({ "entry": { "source": "network", "level": "error", "text": "Failed to load resource: 404", "url": "https://a.test/x.png" } }),
        None,
    );
    cdp.emit("Log.entryAdded", json!({ "entry": { "source": "violation", "level": "verbose", "text": "[Violation] slow" } }), None);
    cdp.emit("Target.attachedToTarget", json!({ "sessionId": "c1", "targetInfo": { "type": "iframe", "url": "https://b.test/" } }), None);
    cdp.emit("Runtime.consoleAPICalled", log("from iframe", 1), Some("c1"));
    settle().await;
    assert!(cdp.calls("Runtime.enable").iter().any(|(_, session)| session.as_deref() == Some("c1")));
    assert!(cdp.calls("Log.enable").iter().any(|(_, session)| session.is_none()));

    let (_, errors) = call(&ctx, console.as_ref(), json!({ "action": "read", "errorsOnly": true })).await;
    let texts: Vec<&str> = errors["entries"].as_array().unwrap().iter().map(|entry| entry["text"].as_str().unwrap()).collect();
    assert_eq!(texts, ["bad", "Failed to load resource: 404"], "{errors}");
    assert_eq!(errors["entries"][1]["source"], json!("network"));
    let (_, rest) = call(&ctx, console.as_ref(), json!({ "action": "read" })).await;
    let entries = rest["entries"].as_array().unwrap();
    let texts: Vec<&str> = entries.iter().map(|entry| entry["text"].as_str().unwrap()).collect();
    assert_eq!(texts, ["first", "from iframe"], "{rest}");
    assert_eq!(entries[1]["target"], json!("iframe"));
    let (_, empty) = call(&ctx, console.as_ref(), json!({ "action": "read" })).await;
    assert_eq!(empty["entries"], json!([]));
}

#[tokio::test]
async fn every_capture_needs_a_tab() {
    let cdp = FakeCdp::new();
    let ctx = context(cdp, vec![std::env::temp_dir()]);
    for tool in crate::tools() {
        let name = tool.spec().name;
        let required = tool.spec().input_schema["required"].clone();
        assert!(required.as_array().is_some_and(|r| r.contains(&json!("tab"))), "{name} requires tab in its schema");
        let action = if name == "console" { "read" } else { "status" };
        let (error, text) = call(&ctx, tool.as_ref(), json!({ "action": action, "baseline": "x.png", "tab": null })).await;
        assert!(error, "{name}");
        assert!(text.as_str().is_some_and(|t| t.contains("Pass `tab`")), "{name}: {text}");
    }
}

#[tokio::test]
async fn a_network_stop_returns_the_newest_exchanges() {
    let cdp = FakeCdp::new();
    let ctx = context(cdp.clone(), vec![]);
    let network = tool("network");
    assert!(!call(&ctx, network.as_ref(), json!({ "action": "start" })).await.0);
    for i in 0..25 {
        let id = i.to_string();
        cdp.emit(
            "Network.requestWillBeSent",
            json!({ "requestId": id, "type": "XHR", "request": { "url": format!("https://a.test/{i}"), "method": "GET", "headers": {} } }),
            None,
        );
        let response = json!({ "status": 200, "statusText": "OK", "headers": { "content-type": "application/json" }, "mimeType": "application/json" });
        cdp.emit("Network.responseReceived", json!({ "requestId": id, "response": response }), None);
        cdp.emit("Network.loadingFinished", json!({ "requestId": id }), None);
    }
    settle().await;
    let (error, stopped) = call(&ctx, network.as_ref(), json!({ "action": "stop" })).await;
    assert!(!error, "{stopped}");
    assert_eq!(stopped["entryCount"], json!(25), "{stopped}");
    assert_eq!(stopped["responseCount"], json!(25), "the counters cover every exchange: {stopped}");
    let exchanges = stopped["exchanges"].as_array().unwrap();
    assert_eq!(exchanges.len(), 20, "a stop returns the newest 20 exchanges: {stopped}");
    assert_eq!(exchanges[19]["request"]["url"], json!("https://a.test/24"), "{stopped}");
    assert_eq!(stopped["omitted"], json!(5), "{stopped}");
    assert!(stopped["note"].as_str().unwrap().contains("limit"), "{stopped}");
    // Bodies are opt-in, and nothing fetched one here.
    assert!(exchanges.iter().all(|exchange| exchange["request"].get("body").is_none()), "{stopped}");
    assert!(cdp.calls("Network.getResponseBody").is_empty());
    // An explicit limit is honoured as asked.
    assert!(!call(&ctx, network.as_ref(), json!({ "action": "start" })).await.0);
    cdp.emit(
        "Network.requestWillBeSent",
        json!({ "requestId": "1", "type": "Fetch", "request": { "url": "https://a.test/one", "method": "GET", "headers": {} } }),
        None,
    );
    settle().await;
    let (_, stopped) = call(&ctx, network.as_ref(), json!({ "action": "stop", "limit": 100 })).await;
    assert!(stopped.get("omitted").is_none(), "{stopped}");
}

#[tokio::test]
async fn a_refused_limit_does_not_cost_the_capture() {
    let cdp = FakeCdp::new();
    let ctx = context(cdp.clone(), vec![]);
    let network = tool("network");
    assert!(!call(&ctx, network.as_ref(), json!({ "action": "start" })).await.0);
    cdp.emit(
        "Network.requestWillBeSent",
        json!({ "requestId": "1", "type": "Fetch", "request": { "url": "https://a.test/one", "method": "GET", "headers": {} } }),
        None,
    );
    settle().await;
    // Arguments are checked before the capture is touched: a bad `limit` is answered, and the capture keeps running.
    let (error, refused) = call(&ctx, network.as_ref(), json!({ "action": "stop", "limit": 0 })).await;
    assert!(error, "{refused}");
    assert!(refused.as_str().is_some_and(|text| text.contains("limit")), "{refused}");
    let (error, running) = call(&ctx, network.as_ref(), json!({ "action": "status" })).await;
    assert!(!error, "{running}");
    assert_eq!(running["active"], json!(true), "the refused stop left the capture running: {running}");
    let (error, stopped) = call(&ctx, network.as_ref(), json!({ "action": "stop" })).await;
    assert!(!error, "{stopped}");
    assert_eq!(stopped["entryCount"], json!(1), "what it captured is still there: {stopped}");
}

fn console_log(text: &str) -> Value {
    json!({ "type": "log", "args": [{ "type": "string", "value": text }], "executionContextId": 1 })
}

#[tokio::test]
async fn a_console_read_returns_the_newest_entries() {
    let cdp = FakeCdp::new();
    let ctx = context(cdp.clone(), vec![]);
    let console = tool("console");
    assert!(!call(&ctx, console.as_ref(), json!({ "action": "start" })).await.0);
    for i in 0..30 {
        cdp.emit("Runtime.consoleAPICalled", console_log(&format!("line {i}")), None);
    }
    settle().await;
    let (error, read) = call(&ctx, console.as_ref(), json!({ "action": "read" })).await;
    assert!(!error, "{read}");
    let entries = read["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 20, "a read returns the newest 20 by default: {read}");
    assert_eq!(entries[0]["text"], json!("line 10"), "{read}");
    assert_eq!(read["omitted"], json!(10), "{read}");
    assert!(read["note"].as_str().unwrap().contains("limit"), "{read}");
    // An explicit limit is honoured as asked.
    let (_, rest) = call(&ctx, console.as_ref(), json!({ "action": "read", "limit": 5 })).await;
    assert_eq!(rest["entries"].as_array().unwrap().len(), 5, "{rest}");
    assert_eq!(rest["omitted"], json!(5), "{rest}");
}

#[tokio::test]
async fn a_console_read_stays_under_its_byte_cap() {
    let cdp = FakeCdp::new();
    let ctx = context(cdp.clone(), vec![]);
    let console = tool("console");
    assert!(!call(&ctx, console.as_ref(), json!({ "action": "start" })).await.0);
    for i in 0..30 {
        cdp.emit("Runtime.consoleAPICalled", console_log(&format!("{i} {}", "x".repeat(400))), None);
    }
    settle().await;
    let (error, read) = call(&ctx, console.as_ref(), json!({ "action": "read" })).await;
    assert!(!error, "{read}");
    let entries = read["entries"].as_array().unwrap();
    assert!(serde_json::to_string(entries).unwrap().len() <= 4_096, "the entries fit the cap: {}", entries.len());
    assert!(entries.len() < 20, "long entries are held back: {}", entries.len());
    assert!(read["omitted"].as_u64().unwrap() >= 10, "{read}");
    // An explicit limit isn't capped: the caller asked for it.
    let (_, asked) = call(&ctx, console.as_ref(), json!({ "action": "read", "limit": 8, "since": 0 })).await;
    assert_eq!(asked["entries"].as_array().unwrap().len(), 8, "{asked}");
}
