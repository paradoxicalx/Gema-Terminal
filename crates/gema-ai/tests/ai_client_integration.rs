//! Integration tests for `gema-ai` HTTP client using local mock endpoints.

use std::sync::{Arc, Mutex};

use gema_ai::client::{
    send_agent_turn, send_chat, test_connection, AiConversationMessage, AiMessage, AiRequestConfig,
    AiRole,
};
use gema_ai::tools::AgentToolCall;
use gema_core::domain::AiProvider;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use zeroize::Zeroizing;

async fn spawn_mock_http_server(
    response_status: &'static str,
    response_body: &'static str,
) -> (String, Arc<Mutex<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let captured = Arc::new(Mutex::new(String::new()));
    let cap_clone = Arc::clone(&captured);

    tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = vec![0u8; 8192];
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let req_str = String::from_utf8_lossy(&buf[..n]).to_string();
            *cap_clone.lock().unwrap() = req_str;

            let reply = format!(
                "HTTP/1.1 {response_status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
                response_body.len()
            );
            let _ = stream.write_all(reply.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });

    (format!("http://{addr}"), captured)
}

#[tokio::test]
async fn openai_compat_chat_and_test_connection_succeed() {
    let (base_url, captured) = spawn_mock_http_server(
        "200 OK",
        r#"{"choices":[{"message":{"content":"OK from Ollama mock"}}]}"#,
    )
    .await;

    let cfg = AiRequestConfig {
        provider: AiProvider::Ollama,
        base_url: format!("{base_url}/v1"),
        model: "llama3.2".to_string(),
        api_key: None,
        temperature: 0.2,
    };
    let res = test_connection(&cfg).await.expect("test connection");
    assert!(res.contains("OK from Ollama mock"));

    let raw_req = captured.lock().unwrap().clone();
    assert!(raw_req.starts_with("POST /v1/chat/completions "));
    assert!(raw_req.contains("\"model\":\"llama3.2\""));
}

#[tokio::test]
async fn anthropic_sends_x_api_key_header_and_parses_content() {
    let (base_url, captured) = spawn_mock_http_server(
        "200 OK",
        r#"{"content":[{"type":"text","text":"Use `systemctl status nginx`."}]}"#,
    )
    .await;

    let cfg = AiRequestConfig {
        provider: AiProvider::Anthropic,
        base_url: format!("{base_url}/v1"),
        model: "claude-3-5-sonnet-latest".to_string(),
        api_key: Some(Zeroizing::new("ant-secret-123".to_string())),
        temperature: 0.3,
    };
    let reply = send_chat(
        &cfg,
        &[
            AiMessage {
                role: AiRole::System,
                content: "Sys prompt".into(),
            },
            AiMessage {
                role: AiRole::User,
                content: "Check nginx".into(),
            },
        ],
    )
    .await
    .expect("anthropic reply");
    assert_eq!(reply, "Use `systemctl status nginx`.");

    let raw_req = captured.lock().unwrap().to_ascii_lowercase();
    assert!(raw_req.starts_with("post /v1/messages "));
    assert!(raw_req.contains("x-api-key: ant-secret-123"));
}

#[tokio::test]
async fn gemini_uses_header_key_never_url_query_and_parses_candidates() {
    let (base_url, captured) = spawn_mock_http_server(
        "200 OK",
        r#"{"candidates":[{"content":{"parts":[{"text":"Try `df -h`."}]}}]}"#,
    )
    .await;

    let cfg = AiRequestConfig {
        provider: AiProvider::Gemini,
        base_url: format!("{base_url}/v1beta"),
        model: "gemini-2.0-flash".to_string(),
        api_key: Some(Zeroizing::new("gem-secret-xyz".to_string())),
        temperature: 0.3,
    };
    let reply = send_chat(
        &cfg,
        &[AiMessage {
            role: AiRole::User,
            content: "Disk space?".into(),
        }],
    )
    .await
    .expect("gemini reply");
    assert_eq!(reply, "Try `df -h`.");

    let raw_req = captured.lock().unwrap().clone();
    assert!(raw_req.starts_with("POST /v1beta/models/gemini-2.0-flash:generateContent "));
    assert!(!raw_req.contains("?key="));
    assert!(raw_req
        .to_ascii_lowercase()
        .contains("x-goog-api-key: gem-secret-xyz"));
}

async fn spawn_mock_sequence_server(
    responses: Vec<(&'static str, &'static str, &'static str)>,
) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let captured = Arc::new(Mutex::new(Vec::new()));
    let cap_clone = Arc::clone(&captured);

    tokio::spawn(async move {
        for (status, content_type, body) in responses {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = vec![0u8; 16384];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req_str = String::from_utf8_lossy(&buf[..n]).to_string();
                cap_clone.lock().unwrap().push(req_str);

                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.shutdown().await;
            }
        }
    });

    (format!("http://{addr}"), captured)
}

#[tokio::test]
async fn openai_sse_streams_text_and_assembles_fragmented_tool_calls() {
    let sse_body = concat!(
        "data: {\"choices\":[{\"delta\":{\"content\":\"Checking \"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"disk...\"}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"run_command\",\"arguments\":\"{\\\"command\\\":\\\"df \"}}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"-h\\\",\\\"reason\\\":\\\"check space\\\"}\"}}]}}]}\n\n",
        "data: [DONE]\n\n",
    );
    let (base_url, _) =
        spawn_mock_sequence_server(vec![("200 OK", "text/event-stream", sse_body)]).await;

    let cfg = AiRequestConfig {
        provider: AiProvider::Openai,
        base_url: format!("{base_url}/v1"),
        model: "gpt-4o-mini".into(),
        api_key: Some(Zeroizing::new("sk-test".into())),
        temperature: 0.2,
    };

    let mut deltas = Vec::new();
    let out = send_agent_turn(
        &cfg,
        &[AiConversationMessage::User("check disk".into())],
        true,
        |d| deltas.push(d.to_string()),
    )
    .await
    .expect("openai sse agent turn");

    assert_eq!(deltas, vec!["Checking ", "disk..."]);
    assert_eq!(out.text, "Checking disk...");
    assert_eq!(out.tool_calls.len(), 1);
    assert_eq!(out.tool_calls[0].id, "call_1");
    assert_eq!(
        out.tool_calls[0].call,
        AgentToolCall::RunCommand {
            command: "df -h".into(),
            reason: "check space".into(),
        }
    );
}

#[tokio::test]
async fn openai_retries_without_tools_when_server_rejects_tool_schema() {
    let (base_url, requests) = spawn_mock_sequence_server(vec![
        (
            "400 Bad Request",
            "application/json",
            r#"{"error":{"message":"tools not supported by model"}}"#,
        ),
        (
            "200 OK",
            "application/json",
            r#"{"choices":[{"message":{"content":"Run `uname -a` to inspect kernel."}}]}"#,
        ),
    ])
    .await;

    let cfg = AiRequestConfig {
        provider: AiProvider::Ollama,
        base_url: format!("{base_url}/v1"),
        model: "phi3:mini".into(),
        api_key: None,
        temperature: 0.2,
    };

    let out = send_agent_turn(
        &cfg,
        &[AiConversationMessage::User("kernel version?".into())],
        true,
        |_| {},
    )
    .await
    .expect("retry without tools");

    assert!(out.text.contains("uname -a"));
    let reqs = requests.lock().unwrap();
    assert_eq!(reqs.len(), 2);
    assert!(reqs[0].contains("\"tools\""));
    assert!(!reqs[1].contains("\"tools\""));
}

#[tokio::test]
async fn anthropic_sse_streams_text_and_assembles_tool_use_input_json() {
    let sse_body = concat!(
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Inspecting config\"}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_99\",\"name\":\"read_file\",\"input\":{}}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"path\\\":\\\"/etc/nginx/nginx.conf\\\"}\"}}\n\n",
        "event: content_block_stop\n",
        "data: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
    );
    let (base_url, _) =
        spawn_mock_sequence_server(vec![("200 OK", "text/event-stream", sse_body)]).await;

    let cfg = AiRequestConfig {
        provider: AiProvider::Anthropic,
        base_url: format!("{base_url}/v1"),
        model: "claude-3-5-sonnet-latest".into(),
        api_key: Some(Zeroizing::new("ant-key".into())),
        temperature: 0.2,
    };

    let mut streamed = String::new();
    let out = send_agent_turn(
        &cfg,
        &[AiConversationMessage::User("check nginx".into())],
        true,
        |d| streamed.push_str(d),
    )
    .await
    .expect("anthropic sse");

    assert_eq!(streamed, "Inspecting config");
    assert_eq!(out.tool_calls.len(), 1);
    assert_eq!(out.tool_calls[0].id, "toolu_99");
    assert_eq!(
        out.tool_calls[0].call,
        AgentToolCall::ReadFile {
            path: "/etc/nginx/nginx.conf".into(),
            max_lines: None,
            reason: "".into(),
        }
    );
}

#[tokio::test]
async fn gemini_sse_streams_text_and_parses_function_call() {
    let sse_body = concat!(
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"Checking MikroTik...\"}]}}]}\n\n",
        "data: {\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{\"name\":\"run_command\",\"args\":{\"command\":\"/system resource print\",\"reason\":\"read router cpu and ram\"}}}]}}]}\n\n",
    );
    let (base_url, requests) =
        spawn_mock_sequence_server(vec![("200 OK", "text/event-stream", sse_body)]).await;

    let cfg = AiRequestConfig {
        provider: AiProvider::Gemini,
        base_url: format!("{base_url}/v1beta"),
        model: "gemini-2.5-flash".into(),
        api_key: Some(Zeroizing::new("gem-key".into())),
        temperature: 0.2,
    };

    let mut streamed = String::new();
    let out = send_agent_turn(
        &cfg,
        &[AiConversationMessage::User("router status".into())],
        true,
        |d| streamed.push_str(d),
    )
    .await
    .expect("gemini sse");

    assert_eq!(streamed, "Checking MikroTik...");
    assert_eq!(out.tool_calls.len(), 1);
    assert_eq!(
        out.tool_calls[0].call,
        AgentToolCall::RunCommand {
            command: "/system resource print".into(),
            reason: "read router cpu and ram".into(),
        }
    );
    let req = &requests.lock().unwrap()[0];
    assert!(req.contains(":streamGenerateContent?alt=sse"));
    assert!(!req.contains("?key="));
}
