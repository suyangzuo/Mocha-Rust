use crate::exam::{create_submission_database, student_from_json};
use crate::lan::{
    bind_udp_socket, broadcast_targets, get_local_lan_ip, http_request_json_on, http_request_raw_on,
    parse_protocol_message, HTTP_PORT, CLIENT_UDP_PORT, SERVER_UDP_PORT,
};
use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub struct ClientEvent {
    pub name: &'static str,
    pub payload: Value,
}

struct ClientState {
    active_host: Option<String>,
    active_port: u16,
    connected: bool,
    candidates: Vec<(String, u16)>,
    student: Option<Value>,
    student_version: u64,
    paper: Option<Value>,
    submitted: bool,
    progress: Value,
}

struct ClientInner {
    user_data_dir: PathBuf,
    client_id: String,
    state: Mutex<ClientState>,
    connecting: AtomicBool,
    heartbeating: AtomicBool,
    force_logout_pending: AtomicBool,
    stop_tx: watch::Sender<bool>,
    events: broadcast::Sender<ClientEvent>,
}

#[derive(Clone)]
pub struct ClientService {
    inner: Arc<ClientInner>,
}

struct FlagReset<'a>(&'a AtomicBool);
impl Drop for FlagReset<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl ClientService {
    pub fn new(user_data_dir: PathBuf) -> Self {
        let (stop_tx, _) = watch::channel(false);
        let (events, _) = broadcast::channel(256);
        Self {
            inner: Arc::new(ClientInner {
                user_data_dir,
                client_id: Uuid::new_v4().to_string(),
                state: Mutex::new(ClientState {
                    active_host: None,
                    active_port: HTTP_PORT,
                    connected: false,
                    candidates: vec![("127.0.0.1".to_string(), HTTP_PORT)],
                    student: None,
                    student_version: 0,
                    paper: None,
                    submitted: false,
                    progress: json!({}),
                }),
                connecting: AtomicBool::new(false),
                heartbeating: AtomicBool::new(false),
                force_logout_pending: AtomicBool::new(false),
                stop_tx,
                events,
            }),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ClientEvent> {
        self.inner.events.subscribe()
    }

    fn emit(&self, name: &'static str, payload: Value) {
        let _ = self.inner.events.send(ClientEvent { name, payload });
    }

    pub fn close(&self) {
        let _ = self.inner.stop_tx.send(true);
    }

    pub async fn start(&self) {
        let socket = bind_udp_socket(CLIENT_UDP_PORT).ok().map(Arc::new);
        if let Some(recv_socket) = socket.clone() {
            let weak_inner = Arc::downgrade(&self.inner);
            let mut stop_rx = self.inner.stop_tx.subscribe();
            tokio::spawn(async move {
                let mut buffer = vec![0u8; 65536];
                loop {
                    tokio::select! {
                        _ = stop_rx.changed() => break,
                        result = recv_socket.recv_from(&mut buffer) => {
                            let Ok((len, remote)) = result else { continue };
                            let Some(message) = parse_protocol_message(&buffer[..len]) else { continue };
                            let kind = message.get("kind").and_then(Value::as_str).unwrap_or("");
                            if matches!(kind, "server" | "scan") {
                                if let Some(inner) = weak_inner.upgrade() {
                                    let address = remote.ip().to_canonical().to_string();
                                    let port = message
                                        .get("httpPort")
                                        .and_then(Value::as_u64)
                                        .filter(|p| *p > 0 && *p <= u16::MAX as u64)
                                        .map(|p| p as u16)
                                        .unwrap_or(HTTP_PORT);
                                    let mut state = inner.state.lock();
                                    if let Some(entry) =
                                        state.candidates.iter_mut().find(|(h, _)| h == &address)
                                    {
                                        entry.1 = port;
                                    } else {
                                        state.candidates.push((address.clone(), port));
                                    }
                                    if state.active_host.as_deref() == Some(address.as_str()) {
                                        state.active_port = port;
                                    }
                                }
                            }
                        }
                    }
                }
            });
        }

        let mut stop_tick = self.inner.stop_tx.subscribe();
        let service = self.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_millis(500));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = stop_tick.changed() => break,
                    _ = interval.tick() => {
                        if let Some(udp) = &socket {
                            let lan_ip = get_local_lan_ip();
                            for (host, port) in broadcast_targets(SERVER_UDP_PORT) {
                                crate::lan::send_udp(udp, &json!({"kind": "hello", "clientId": service.inner.client_id, "lanIp": lan_ip}), &host, port).await;
                            }
                        }
                        let check = service.clone();
                        tokio::spawn(async move { check.check_connection().await; });
                        let beat = service.clone();
                        tokio::spawn(async move { beat.heartbeat().await; });
                    }
                }
            }
        });
        self.check_connection().await;
    }

    pub fn connection(&self) -> Value {
        let state = self.inner.state.lock();
        json!({"connected": state.connected, "host": state.active_host, "httpPort": state.active_port})
    }

    pub async fn check_connection(&self) {
        if self.inner.connecting.swap(true, Ordering::SeqCst) {
            return;
        }
        let _reset = FlagReset(&self.inner.connecting);
        let (active, candidates, current_exam_id) = {
            let state = self.inner.state.lock();
            let exam = state
                .paper
                .as_ref()
                .and_then(|p| p.get("examId"))
                .and_then(Value::as_str)
                .map(str::to_string);
            (
                state.active_host.clone().map(|h| (h, state.active_port)),
                state.candidates.clone(),
                exam,
            )
        };
        let mut hosts: Vec<(String, u16)> = Vec::new();
        if let Some(entry) = active.filter(|(s, _)| !s.is_empty()) {
            hosts.push(entry);
        }
        for candidate in candidates {
            if !hosts.contains(&candidate) {
                hosts.push(candidate);
            }
        }
        let mut found_server = None;
        let mut reset_exam = false;
        for (host, port) in hosts {
            if let Ok(health) =
                http_request_json_on(&host, port, "/api/health", "GET", None, &[], 350).await
            {
                let health_exam = health.get("examId").and_then(Value::as_str).unwrap_or("");
                if current_exam_id
                    .as_deref()
                    .map(|id| id != health_exam)
                    .unwrap_or(false)
                {
                    reset_exam = true;
                }
                found_server = Some((host, port));
                break;
            }
        }
        if let Some((host, port)) = &found_server {
            let mut state = self.inner.state.lock();
            state.active_host = Some(host.clone());
            state.active_port = *port;
            state.connected = true;
            if reset_exam {
                state.paper = None;
                state.student = None;
                state.student_version = 0;
                state.progress = json!({});
                state.submitted = false;
            }
            if reset_exam {
                drop(state);
                self.emit("client:exam-reset", Value::Null);
            }
        } else {
            let mut state = self.inner.state.lock();
            state.connected = false;
            state.active_host = None;
            state.active_port = HTTP_PORT;
        }
        self.emit("client:connection", self.connection());
    }

    pub async fn heartbeat(&self) {
        if self.inner.force_logout_pending.load(Ordering::SeqCst) {
            return;
        }
        let (host, port, student, version, progress, submitted, exam_id, lan_ip) = {
            let state = self.inner.state.lock();
            if !state.connected {
                return;
            }
            let Some(host) = state.active_host.clone() else {
                return;
            };
            (
                host,
                state.active_port,
                state.student.clone(),
                state.student_version,
                state.progress.clone(),
                state.submitted,
                state
                    .paper
                    .as_ref()
                    .and_then(|p| p.get("examId"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
                get_local_lan_ip(),
            )
        };
        if self.inner.heartbeating.swap(true, Ordering::SeqCst) {
            return;
        }
        let _reset = FlagReset(&self.inner.heartbeating);
        let payload = if let Some(student) = &student {
            let mut object = Map::new();
            object.insert(
                "clientId".into(),
                Value::String(self.inner.client_id.clone()),
            );
            object.insert("lanIp".into(), Value::String(lan_ip));
            object.insert("student".into(), student.clone());
            object.insert("studentVersion".into(), json!(version));
            object.insert("progress".into(), progress);
            object.insert("submitted".into(), Value::Bool(submitted));
            if let Some(exam_id) = exam_id {
                object.insert("examId".into(), Value::String(exam_id));
            }
            Value::Object(object)
        } else {
            json!({"clientId": self.inner.client_id, "lanIp": lan_ip})
        };
        let Ok(result) =
            http_request_json_on(&host, port, "/api/heartbeat", "POST", Some(&payload), &[], 1200).await
        else {
            return;
        };
        if result.get("forceLogout").map(js_truthy).unwrap_or(false) {
            self.handle_forced_logout(&result).await;
            return;
        }
        if result.get("submitted").and_then(Value::as_bool) == Some(true) {
            let mut state = self.inner.state.lock();
            if !state.submitted {
                state.submitted = true;
                drop(state);
                self.emit("client:submitted", Value::Null);
            }
        }
        let Some(updated_student) = result.get("student").filter(|s| s.is_object()).cloned() else {
            return;
        };
        let (changes, _next_version, next_student, exam_for_session) = {
            let mut state = self.inner.state.lock();
            let Some(current_student) = state.student.clone() else {
                return;
            };
            let mut changes = Vec::new();
            for field in ["name", "studentId"] {
                let old = current_student.get(field).cloned().unwrap_or(Value::Null);
                let next = updated_student.get(field).cloned().unwrap_or(Value::Null);
                if old != next {
                    changes.push(json!({"field": field, "oldValue": old, "newValue": next}));
                }
            }
            let next_version = result
                .get("studentVersion")
                .and_then(Value::as_u64)
                .filter(|v| *v > 0)
                .unwrap_or(state.student_version);
            if changes.is_empty() && next_version == state.student_version {
                return;
            }
            state.student = Some(updated_student.clone());
            state.student_version = next_version;
            let exam_id = state
                .paper
                .as_ref()
                .and_then(|p| p.get("examId"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            (changes, next_version, updated_student, exam_id)
        };
        self.remember_candidate_session(&next_student, &exam_for_session);
        self.emit(
            "client:student-updated",
            json!({"student": next_student, "changes": changes}),
        );
    }

    async fn handle_forced_logout(&self, info: &Value) {
        if self.inner.force_logout_pending.swap(true, Ordering::SeqCst) {
            return;
        }
        let _reset = FlagReset(&self.inner.force_logout_pending);
        {
            let mut state = self.inner.state.lock();
            state.student = None;
            state.student_version = 0;
            state.paper = None;
            state.progress = json!({});
            state.submitted = false;
        }
        let (connected, host, port, exam_id) = {
            let state = self.inner.state.lock();
            let info_exam = info
                .get("examId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            (state.connected, state.active_host.clone(), state.active_port, info_exam)
        };
        if connected {
            if let (Some(host), false) = (host, exam_id.is_empty()) {
                let _ = http_request_json_on(
                    &host,
                    port,
                    "/api/logout",
                    "POST",
                    Some(&json!({"clientId": self.inner.client_id, "examId": exam_id})),
                    &[],
                    1000,
                )
                .await;
            }
        }
        self.emit("client:force-logout", json!({"student": info.get("student").cloned().filter(|v| !v.is_null()).unwrap_or(Value::Null)}));
    }

    fn normalize_student(value: &Value) -> Value {
        let clean = |key: &str| -> String {
            value
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect()
        };
        let mut student_id = clean("studentId");
        while student_id.len() < 2 {
            student_id.insert(0, '0');
        }
        json!({"classId": clean("classId"), "name": clean("name"), "studentId": student_id})
    }

    fn session_file(&self) -> PathBuf {
        self.inner.user_data_dir.join("candidate-sessions.json")
    }

    fn read_sessions(&self) -> Map<String, Value> {
        std::fs::read_to_string(self.session_file())
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    }

    fn write_sessions(&self, sessions: &Map<String, Value>) {
        let _ = std::fs::create_dir_all(&self.inner.user_data_dir);
        if let Ok(text) = serde_json::to_string(&Value::Object(sessions.clone())) {
            let _ = std::fs::write(self.session_file(), text);
        }
    }

    fn session_key(student: &Value, exam_id: &str) -> String {
        format!(
            "{}:{}:{}:{}",
            exam_id,
            student.get("classId").and_then(Value::as_str).unwrap_or(""),
            student.get("name").and_then(Value::as_str).unwrap_or(""),
            student
                .get("studentId")
                .and_then(Value::as_str)
                .unwrap_or(""),
        )
    }

    fn candidate_session(&self, student: &Value, exam_id: &str, create: bool) -> Option<String> {
        let key = Self::session_key(student, exam_id);
        let mut sessions = self.read_sessions();
        if let Some(existing) = sessions.get(&key).and_then(Value::as_str) {
            return Some(existing.to_string());
        }
        if !create {
            return None;
        }
        let id = Uuid::new_v4().to_string();
        sessions.insert(key, Value::String(id.clone()));
        self.write_sessions(&sessions);
        Some(id)
    }

    fn remember_candidate_session(&self, student: &Value, exam_id: &str) {
        let Some(candidate_id) = student
            .get("candidateId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        else {
            return;
        };
        if exam_id.is_empty() {
            return;
        }
        let mut sessions = self.read_sessions();
        sessions.insert(
            Self::session_key(student, exam_id),
            Value::String(candidate_id.to_string()),
        );
        self.write_sessions(&sessions);
    }

    pub async fn paper(&self) -> Result<Value, String> {
        let (host, port) = {
            let state = self.inner.state.lock();
            if !state.connected {
                return Err("尚未连接服务端".to_string());
            }
            (
                state
                    .active_host
                    .clone()
                    .ok_or_else(|| "尚未连接服务端".to_string())?,
                state.active_port,
            )
        };
        let paper = http_request_json_on(&host, port, "/api/paper", "GET", None, &[], 1200).await?;
        self.inner.state.lock().paper = Some(paper.clone());
        Ok(paper)
    }

    pub async fn submission_status(&self, value: &Value) -> Result<Value, String> {
        let (host, port, paper) = {
            let state = self.inner.state.lock();
            let Some(host) = state.active_host.clone().filter(|_| state.connected) else {
                return Ok(json!({"submitted": false}));
            };
            let Some(paper) = state.paper.clone() else {
                return Ok(json!({"submitted": false}));
            };
            (host, state.active_port, paper)
        };
        let mut candidate = Self::normalize_student(value);
        let exam_id = paper.get("examId").and_then(Value::as_str).unwrap_or("");
        let candidate_id = self.candidate_session(&candidate, exam_id, false);
        candidate["candidateId"] = candidate_id
            .clone()
            .map(Value::String)
            .unwrap_or(Value::Null);
        if candidate_id.is_none() {
            return Ok(json!({"submitted": false}));
        }
        http_request_json_on(
            &host,
            port,
            "/api/submission-status",
            "POST",
            Some(&json!({"student": candidate, "examId": exam_id})),
            &[],
            1200,
        )
        .await
    }

    pub async fn identity_check(&self, value: &Value) -> Result<Value, String> {
        let (host, port, exam_id) = self
            .connected_exam()
            .map_err(|_| "服务端连接已断开".to_string())?;
        let mut candidate = Self::normalize_student(value);
        candidate["candidateId"] = self
            .candidate_session(&candidate, &exam_id, false)
            .map(Value::String)
            .unwrap_or(Value::Null);
        http_request_json_on(
            &host,
            port,
            "/api/identity-check",
            "POST",
            Some(&json!({"student": candidate, "examId": exam_id, "clientId": self.inner.client_id, "lanIp": get_local_lan_ip()})),
            &[],
            1200,
        )
        .await
    }

    fn connected_exam(&self) -> Result<(String, u16, String), ()> {
        let state = self.inner.state.lock();
        if !state.connected {
            return Err(());
        }
        let Some(host) = state.active_host.clone() else {
            return Err(());
        };
        let exam_id = state
            .paper
            .as_ref()
            .and_then(|p| p.get("examId"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        Ok((host, state.active_port, exam_id))
    }

    pub async fn login(&self, value: &Value) -> Result<Value, String> {
        let (host, port, exam_id) = self
            .connected_exam()
            .map_err(|_| "服务端连接已断开".to_string())?;
        let paper = self
            .inner
            .state
            .lock()
            .paper
            .clone()
            .filter(|p| {
                p.get("sections")
                    .and_then(Value::as_array)
                    .map(|s| !s.is_empty())
                    .unwrap_or(false)
            })
            .ok_or_else(|| "试卷尚未成功读取".to_string())?;
        let mut candidate = Self::normalize_student(value);
        candidate["candidateId"] = Value::String(
            self.candidate_session(&candidate, &exam_id, true)
                .unwrap_or_else(|| Uuid::new_v4().to_string()),
        );
        let lan_ip = get_local_lan_ip();
        let confirm = value
            .get("confirmDuplicate")
            .map(js_truthy)
            .unwrap_or(false);
        let payload = json!({
            "clientId": self.inner.client_id,
            "lanIp": lan_ip,
            "student": candidate,
            "examId": exam_id,
            "confirmDuplicate": confirm,
        });
        let result =
            http_request_json_on(&host, port, "/api/login", "POST", Some(&payload), &[], 1200).await?;
        let version = result
            .get("studentVersion")
            .and_then(Value::as_u64)
            .filter(|v| *v > 0)
            .unwrap_or(1);
        let mut student = result
            .get("student")
            .filter(|s| s.is_object())
            .cloned()
            .unwrap_or(candidate);
        student["ip"] = Value::String(lan_ip);
        self.remember_candidate_session(&student, &exam_id);
        {
            let mut state = self.inner.state.lock();
            state.student_version = version;
            state.student = Some(student.clone());
        }
        Ok(json!({"student": student, "paper": paper}))
    }

    pub fn progress(&self, value: Option<Value>) {
        self.inner.state.lock().progress = value.filter(js_truthy).unwrap_or_else(|| json!({}));
    }

    pub async fn logout(&self) {
        let (host, session) = {
            let mut state = self.inner.state.lock();
            let host = state.active_host.clone().map(|h| (h, state.active_port));
            let session = json!({
                "clientId": self.inner.client_id,
                "student": state.student.clone(),
                "examId": state.paper.as_ref().and_then(|p| p.get("examId")).cloned(),
            });
            let connected = state.connected;
            state.student = None;
            state.student_version = 0;
            state.paper = None;
            state.progress = json!({});
            state.submitted = false;
            (if connected { host } else { None }, session)
        };
        if let Some((host, port)) = host {
            let valid = session.get("student").map(js_truthy).unwrap_or(false)
                && session.get("examId").map(js_truthy).unwrap_or(false);
            if valid {
                let _ =
                    http_request_json_on(&host, port, "/api/logout", "POST", Some(&session), &[], 1000)
                        .await;
            }
        }
    }

    pub async fn submit(&self, answers: &Map<String, Value>) -> Result<Value, String> {
        let (host, port, student, paper) = {
            let state = self.inner.state.lock();
            if !state.connected {
                return Err("考试状态无效，请重新连接".to_string());
            }
            let Some(host) = state.active_host.clone() else {
                return Err("考试状态无效，请重新连接".to_string());
            };
            let (Some(student), Some(paper)) = (state.student.clone(), state.paper.clone()) else {
                return Err("考试状态无效，请重新连接".to_string());
            };
            if state.submitted {
                return Err("试卷已经提交".to_string());
            }
            (host, state.active_port, student, paper)
        };
        let candidate_id = student
            .get("candidateId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let class_id = student
            .get("classId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let exam_id = paper
            .get("examId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let file_path = self.inner.user_data_dir.join(format!(
            "{}-{}-{}-{}.sqlite3",
            student.get("classId").and_then(Value::as_str).unwrap_or(""),
            student.get("name").and_then(Value::as_str).unwrap_or(""),
            student
                .get("studentId")
                .and_then(Value::as_str)
                .unwrap_or(""),
            candidate_id,
        ));
        let mut typed_student = student_from_json(&student);
        typed_student.ip = Some(get_local_lan_ip());
        let answers_clone = answers.clone();
        let paper_clone = paper.clone();
        let file_for_db = file_path.clone();
        let exam_id_for_db = exam_id.clone();
        tokio::task::spawn_blocking(move || {
            create_submission_database(
                &file_for_db,
                &crate::paper::Paper {
                    title: paper_clone
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or("考试试卷")
                        .to_string(),
                    total_score: paper_clone
                        .get("totalScore")
                        .and_then(Value::as_f64)
                        .unwrap_or(0.0),
                    sections: paper_clone
                        .get("sections")
                        .and_then(|s| serde_json::from_value(s.clone()).ok())
                        .unwrap_or_default(),
                },
                &exam_id_for_db,
                &typed_student,
                &answers_clone,
            )
        })
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("提交失败，数据库已保留在本机：{e}"))?;

        let body =
            std::fs::read(&file_path).map_err(|e| format!("提交失败，数据库已保留在本机：{e}"))?;
        let headers = vec![
            (
                "Content-Type".to_string(),
                "application/octet-stream".to_string(),
            ),
            ("Content-Length".to_string(), body.len().to_string()),
            ("X-Exam-Client".to_string(), self.inner.client_id.clone()),
            ("X-Exam-Id".to_string(), exam_id),
            ("X-Candidate-Id".to_string(), candidate_id),
        ];
        match http_request_raw_on(
            &host,
            port,
            &format!("/api/results/{class_id}"),
            "PUT",
            &headers,
            Some(body),
            15000,
        )
        .await
        {
            Ok(_) => {
                self.inner.state.lock().submitted = true;
                self.heartbeat().await;
                Ok(json!({"ok": true}))
            }
            Err(error) => Err(format!("提交失败，数据库已保留在本机：{error}")),
        }
    }

    pub fn current_student(&self) -> Option<Value> {
        self.inner.state.lock().student.clone()
    }

    pub fn is_submitted(&self) -> bool {
        self.inner.state.lock().submitted
    }

    pub fn client_id(&self) -> &str {
        &self.inner.client_id
    }
}

fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|v| v != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}
