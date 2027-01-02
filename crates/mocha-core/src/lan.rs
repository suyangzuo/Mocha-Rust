use serde_json::{Map, Value};
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::HashSet;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Duration;

pub const PROTOCOL: &str = "lan-exam-v1";
pub const SERVER_UDP_PORT: u16 = 41234;
pub const CLIENT_UDP_PORT: u16 = 41235;
pub const HTTP_PORT: u16 = 41731;

#[derive(Debug, Clone, PartialEq)]
pub struct NetworkInfo {
    pub address: String,
    pub broadcast: String,
}

pub fn ipv4_networks() -> Vec<NetworkInfo> {
    let mut result = Vec::new();
    if let Ok(interfaces) = if_addrs::get_if_addrs() {
        for interface in interfaces {
            if let if_addrs::IfAddr::V4(v4) = interface.addr {
                if v4.ip.is_loopback() {
                    continue;
                }
                let broadcast = v4.broadcast.unwrap_or_else(|| {
                    let ip = u32::from(v4.ip);
                    let mask = u32::from(v4.netmask);
                    Ipv4Addr::from(ip | !mask)
                });
                result.push(NetworkInfo {
                    address: v4.ip.to_string(),
                    broadcast: broadcast.to_string(),
                });
            }
        }
    }
    result
}

pub fn get_local_lan_ip() -> String {
    ipv4_networks()
        .into_iter()
        .next()
        .map(|n| n.address)
        .unwrap_or_else(|| "127.0.0.1".to_string())
}

pub fn broadcast_targets(port: u16) -> Vec<(String, u16)> {
    let mut hosts: Vec<String> = ipv4_networks().into_iter().map(|n| n.broadcast).collect();
    hosts.extend(["255.255.255.255".to_string(), "127.0.0.1".to_string()]);
    let mut seen = HashSet::new();
    hosts
        .into_iter()
        .filter(|h| seen.insert(h.clone()))
        .map(|h| (h, port))
        .collect()
}

pub fn bind_udp_socket(port: u16) -> io::Result<tokio::net::UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    let address = SocketAddr::from(([0, 0, 0, 0], port));
    socket.bind(&address.into())?;
    socket.set_broadcast(true)?;
    socket.set_nonblocking(true)?;
    let socket: UdpSocket = socket.into();
    tokio::net::UdpSocket::from_std(socket)
}

pub async fn send_udp(socket: &tokio::net::UdpSocket, payload: &Value, host: &str, port: u16) {
    let mut object = Map::new();
    object.insert("protocol".to_string(), Value::String(PROTOCOL.to_string()));
    if let Some(fields) = payload.as_object() {
        for (key, value) in fields {
            object.insert(key.clone(), value.clone());
        }
    }
    if let Ok(bytes) = serde_json::to_vec(&Value::Object(object)) {
        let _ = socket.send_to(&bytes, (host, port)).await;
    }
}

pub fn parse_protocol_message(bytes: &[u8]) -> Option<Value> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    if value.get("protocol").and_then(Value::as_str) == Some(PROTOCOL) {
        Some(value)
    } else {
        None
    }
}

static HTTP_CLIENT: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
});

pub fn http_client() -> reqwest::Client {
    HTTP_CLIENT.clone()
}

pub async fn http_request_raw(
    host: &str,
    path: &str,
    method: &str,
    headers: &[(String, String)],
    body: Option<Vec<u8>>,
    timeout_ms: u64,
) -> Result<Vec<u8>, String> {
    http_request_raw_on(host, HTTP_PORT, path, method, headers, body, timeout_ms).await
}

pub async fn http_request_raw_on(
    host: &str,
    port: u16,
    path: &str,
    method: &str,
    headers: &[(String, String)],
    body: Option<Vec<u8>>,
    timeout_ms: u64,
) -> Result<Vec<u8>, String> {
    let url = format!("http://{host}:{port}{path}");
    let client = http_client();
    let method = reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?;
    let mut request = client
        .request(method, url)
        .timeout(Duration::from_millis(timeout_ms));
    for (key, value) in headers {
        request = request.header(key, value);
    }
    if let Some(body) = body {
        request = request.body(body);
    }
    let response = request.send().await.map_err(|e| {
        if e.is_timeout() {
            "连接超时".to_string()
        } else {
            e.to_string()
        }
    })?;
    let status = response.status();
    let bytes = response.bytes().await.map_err(|e| e.to_string())?.to_vec();
    if !status.is_success() {
        let text = String::from_utf8_lossy(&bytes);
        let preview: String = text.chars().take(200).collect();
        let message = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
            .unwrap_or(preview);
        return Err(format!("HTTP {}: {}", status.as_u16(), message));
    }
    Ok(bytes)
}

pub async fn http_request_json(
    host: &str,
    path: &str,
    method: &str,
    body: Option<&Value>,
    extra_headers: &[(String, String)],
    timeout_ms: u64,
) -> Result<Value, String> {
    http_request_json_on(host, HTTP_PORT, path, method, body, extra_headers, timeout_ms).await
}

pub async fn http_request_json_on(
    host: &str,
    port: u16,
    path: &str,
    method: &str,
    body: Option<&Value>,
    extra_headers: &[(String, String)],
    timeout_ms: u64,
) -> Result<Value, String> {
    let mut headers = Vec::new();
    let body_bytes = if let Some(value) = body {
        headers.push(("Content-Type".to_string(), "application/json".to_string()));
        Some(serde_json::to_vec(value).map_err(|e| e.to_string())?)
    } else {
        None
    };
    headers.extend(extra_headers.iter().cloned());
    let bytes =
        http_request_raw_on(host, port, path, method, &headers, body_bytes, timeout_ms).await?;
    if bytes.is_empty() {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).to_string())))
}

pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[index + 1..index + 3]) {
                if let Ok(value) = u8::from_str_radix(hex, 16) {
                    out.push(value);
                    index += 3;
                    continue;
                }
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}
