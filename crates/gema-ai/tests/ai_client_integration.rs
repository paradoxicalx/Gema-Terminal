//! Integration tests for `gema-ai` HTTP client using local mock endpoints.

use std::sync::{Arc, Mutex};

use gema_ai::client::{send_chat, test_connection, AiMessage, AiRequestConfig, AiRole};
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
