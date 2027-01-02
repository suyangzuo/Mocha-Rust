use crate::docx::{create_quality_analysis_docx, ExportStudent, ExportType};
use crate::exam::{
    grade_submission, now_iso, read_submission, save_grades, update_submission_student,
    GradingResult, Student,
};
use crate::lan::{
    bind_udp_socket, broadcast_targets, parse_protocol_message, percent_decode, send_udp,
    CLIENT_UDP_PORT, HTTP_PORT, SERVER_UDP_PORT,
};
use crate::paper::{all_questions, extract_subject, parse_paper, public_paper, Paper};
use anyhow::{anyhow, Result};
use bytes::Bytes;
use chrono::Utc;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::sync::watch;
use uuid::Uuid;

#[cfg(windows)]
fn set_hidden_attribute(path: &Path) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, INVALID_FILE_ATTRIBUTES,
    };
    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let current = GetFileAttributesW(wide.as_ptr());
        let next = if current == INVALID_FILE_ATTRIBUTES {
            FILE_ATTRIBUTE_HIDDEN
        } else {
            current | FILE_ATTRIBUTE_HIDDEN
        };
        SetFileAttributesW(wide.as_ptr(), next);
    }
}

#[cfg(not(windows))]
fn set_hidden_attribute(_path: &Path) {}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientRecord {
    pub client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub student: Option<Value>,
    #[serde(default = "empty_object")]
    pub progress: Value,
    #[serde(default)]
    pub submitted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logged_in: Option<bool>,
    #[serde(default)]
    pub last_seen: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lan_ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_order: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_login_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_version: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_acknowledged_version: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submitted_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grading: Option<GradingResult>,
}

fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|v| v != 0.0 && !v.is_nan()).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}

impl ClientRecord {
    fn fresh(client_id: &str) -> Self {
        Self {
            client_id: client_id.to_string(),
            candidate_id: None,
            student: None,
            progress: empty_object(),
            submitted: false,
            logged_in: None,
            last_seen: 0,
            lan_ip: None,
            address: None,
            login_order: None,
            first_login_at: None,
            profile_version: None,
            profile_acknowledged_version: None,
            score: None,
            submitted_at: None,
            grading: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ServerEvent {
    Change,
    LoginRejected(Value),
}

pub type EventHandler = Arc<dyn Fn(ServerEvent) + Send + Sync>;

struct ServerState {
    paper: Option<Paper>,
    paper_path: Option<PathBuf>,
    paper_file_name: String,
    paper_subject: String,
    paper_error: String,
    clients: HashMap<String, ClientRecord>,
    force_logout_clients: HashMap<String, Option<Value>>,
    exam_id: String,
    next_login_order: u64,
}

struct ServerInner {
    state: Mutex<ServerState>,
    results_dir: PathBuf,
    state_path: PathBuf,
    event_handler: Mutex<Option<EventHandler>>,
    save_tx: Sender<()>,
    stop_tx: watch::Sender<bool>,
    http_port: AtomicU16,
}

impl Drop for ServerInner {
    fn drop(&mut self) {
        self.save_state_now();
        let _ = self.stop_tx.send(true);
    }
}

impl ServerInner {
    fn save_state_now(&self) {
        let snapshot = {
            let state = self.state.lock();
            let clients: Vec<&ClientRecord> = state
                .clients
                .values()
                .filter(|c| c.student.is_some())
                .collect();
            json!({
                "version": 1,
                "examId": state.exam_id,
                "paperFileName": state.paper_file_name,
                "clients": clients,
            })
        };
        if let Some(parent) = self.state_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(text) = serde_json::to_string(&snapshot) {
            let file_name = self
                .state_path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "exam-state.json".to_string());
            let tmp_path = self
                .state_path
                .with_file_name(format!("{file_name}.tmp"));
            if std::fs::write(&tmp_path, &text).is_ok() {
                set_hidden_attribute(&tmp_path);
                if std::fs::rename(&tmp_path, &self.state_path).is_err() {
                    let _ = std::fs::write(&self.state_path, &text);
                    let _ = std::fs::remove_file(&tmp_path);
                }
                set_hidden_attribute(&self.state_path);
            }
        }
    }

    fn schedule_save(&self) {
        let _ = self.save_tx.send(());
    }

    fn emit(&self, event: ServerEvent) {
        if let Some(handler) = self.event_handler.lock().clone() {
            handler(event);
        }
    }
}

#[derive(Clone)]
pub struct ExamService {
    inner: Arc<ServerInner>,
}

pub struct UpdateProfileResult {
    pub value: Value,
    pub student_version: u64,
}

impl ExamService {
    pub fn new(results_dir: PathBuf, initial_paper_path: Option<&Path>) -> Self {
        Self::with_handler(results_dir, initial_paper_path, None)
    }

    pub fn with_handler(
        results_dir: PathBuf,
        initial_paper_path: Option<&Path>,
        handler: Option<EventHandler>,
    ) -> Self {
        Self::with_state_path(
            results_dir,
            std::env::temp_dir().join(".exam-state.json"),
            initial_paper_path,
            handler,
        )
    }

    pub fn with_state_path(
        results_dir: PathBuf,
        state_path: PathBuf,
        initial_paper_path: Option<&Path>,
        handler: Option<EventHandler>,
    ) -> Self {
        let (save_tx, save_rx) = channel::<()>();
        let (stop_tx, _) = watch::channel(false);
        let mut state = ServerState {
            paper: None,
            paper_path: None,
            paper_file_name: String::new(),
            paper_subject: String::new(),
            paper_error: String::new(),
            clients: HashMap::new(),
            force_logout_clients: HashMap::new(),
            exam_id: String::new(),
            next_login_order: 1,
        };
        if let Ok(text) = std::fs::read_to_string(&state_path) {
            if let Ok(saved) = serde_json::from_str::<Value>(&text) {
                state.exam_id = saved
                    .get("examId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                state.paper_file_name = saved
                    .get("paperFileName")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if let Some(list) = saved.get("clients").and_then(Value::as_array) {
                    for item in list {
                        if let Ok(mut client) = serde_json::from_value::<ClientRecord>(item.clone())
                        {
                            if client.student.is_some() && !client.client_id.is_empty() {
                                client.last_seen = 0;
                                state.clients.insert(client.client_id.clone(), client);
                            }
                        }
                    }
                }
                state.next_login_order = state
                    .clients
                    .values()
                    .map(|c| c.login_order.unwrap_or(0))
                    .max()
                    .unwrap_or(0)
                    + 1;
            }
        }
        if state.exam_id.is_empty() {
            state.exam_id = Uuid::new_v4().to_string();
        }

        let inner = Arc::new(ServerInner {
            state: Mutex::new(state),
            results_dir: results_dir.clone(),
            state_path,
            event_handler: Mutex::new(handler),
            save_tx,
            stop_tx,
            http_port: AtomicU16::new(HTTP_PORT),
        });
        let weak_state = Arc::downgrade(&inner);
        std::thread::Builder::new()
            .name("mocha-state-saver".into())
            .spawn(move || {
                let mut dirty = false;
                let mut last_flush = std::time::Instant::now();
                loop {
                    match save_rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(()) => dirty = true,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                            if let Some(inner) = weak_state.upgrade() {
                                inner.save_state_now();
                            }
                            break;
                        }
                    }
                    if dirty && last_flush.elapsed() >= Duration::from_millis(500) {
                        if let Some(inner) = weak_state.upgrade() {
                            inner.save_state_now();
                        } else {
                            break;
                        }
                        dirty = false;
                        last_flush = std::time::Instant::now();
                    }
                }
            })
            .ok();

        let service = Self { inner };
        service.save_state();
        if let Some(path) = initial_paper_path {
            let _ = service.load_paper(path, false, None);
        }
        service
    }

    pub fn set_event_handler(&self, handler: EventHandler) {
        *self.inner.event_handler.lock() = Some(handler);
    }

    pub fn save_state(&self) {
        self.inner.save_state_now();
    }

    pub fn close(&self) {
        self.save_state();
        let _ = self.inner.stop_tx.send(true);
    }

    pub fn load_paper(
        &self,
        file_path: &Path,
        reset: bool,
        paper_file_name: Option<&str>,
    ) -> Result<Value> {
        let result = (|| -> Result<(Paper, String, String)> {
            let markdown = std::fs::read_to_string(file_path)?;
            let paper = parse_paper(&markdown)?;
            let subject = extract_subject(&markdown, &file_path.to_string_lossy());
            let file_name = paper_file_name.map(str::to_string).unwrap_or_else(|| {
                file_path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string()
            });
            Ok((paper, file_name, subject))
        })();
        match result {
            Ok((paper, file_name, subject)) => {
                let public = public_paper(&paper);
                {
                    let mut state = self.inner.state.lock();
                    state.paper = Some(paper);
                    state.paper_path = Some(file_path.to_path_buf());
                    state.paper_file_name = file_name;
                    state.paper_subject = subject;
                    state.paper_error.clear();
                    if reset {
                        state.clients.clear();
                        state.force_logout_clients.clear();
                        state.exam_id = Uuid::new_v4().to_string();
                    }
                }
                self.save_state();
                self.inner.emit(ServerEvent::Change);
                Ok(serde_json::to_value(public)?)
            }
            Err(error) => {
                {
                    let mut state = self.inner.state.lock();
                    state.paper = None;
                    state.paper_error = error.to_string();
                }
                self.inner.emit(ServerEvent::Change);
                Err(error)
            }
        }
    }

    pub fn restore_paper(&self, saved_paper: &Path) -> Result<Value> {
        let name = {
            let state = self.inner.state.lock();
            if state.paper_file_name.is_empty() {
                None
            } else {
                Some(state.paper_file_name.clone())
            }
        };
        let value = self.load_paper(saved_paper, false, name.as_deref())?;
        self.recover_submitted_from_disk();
        Ok(value)
    }

    fn recover_submitted_from_disk(&self) {
        let (exam_id, paper, results_dir) = {
            let state = self.inner.state.lock();
            let Some(paper) = state.paper.clone() else { return };
            if state.exam_id.is_empty() {
                return;
            }
            (
                state.exam_id.clone(),
                paper,
                self.inner.results_dir.clone(),
            )
        };
        let Ok(class_dirs) = std::fs::read_dir(&results_dir) else {
            return;
        };
        let mut submissions = Vec::new();
        for class_entry in class_dirs.flatten() {
            let class_path = class_entry.path();
            if !class_path.is_dir() {
                continue;
            }
            let Ok(files) = std::fs::read_dir(&class_path) else {
                continue;
            };
            for file_entry in files.flatten() {
                let path = file_entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("sqlite3") {
                    continue;
                }
                if path
                    .file_name()
                    .map(|n| n.to_string_lossy().starts_with('.'))
                    .unwrap_or(true)
                {
                    continue;
                }
                let Ok(submission) = read_submission(&path) else {
                    continue;
                };
                if submission.exam_id == exam_id
                    && !submission.student.candidate_id.is_empty()
                    && submission.student.class_id.len() == 4
                    && submission.student.class_id.chars().all(|c| c.is_ascii_digit())
                {
                    submissions.push(submission);
                }
            }
        }
        if submissions.is_empty() {
            return;
        }
        let mut changed = false;
        {
            let mut state = self.inner.state.lock();
            if state.exam_id != exam_id || state.paper.is_none() {
                return;
            }
            for submission in submissions {
                let cid = submission.student.candidate_id.clone();
                let sid = submission.student.student_id;
                let student_id = if sid.len() == 1 {
                    format!("0{sid}")
                } else {
                    sid
                };
                let grading = grade_submission(&paper, &submission.answers);
                let student_value = json!({
                    "classId": submission.student.class_id,
                    "name": submission.student.name,
                    "studentId": student_id,
                    "candidateId": cid,
                    "ip": submission.student.ip,
                });
                let existing_key = state
                    .clients
                    .iter()
                    .find(|(_, c)| c.candidate_id.as_deref() == Some(cid.as_str()))
                    .map(|(k, _)| k.clone());
                if let Some(key) = existing_key {
                    if let Some(record) = state.clients.get_mut(&key) {
                        if !record.submitted {
                            record.submitted = true;
                            record.score = Some(grading.final_score);
                            record.grading = Some(grading);
                            record.submitted_at = Some(now_iso());
                            record.progress = payload_progress(&paper);
                            changed = true;
                        }
                    }
                } else {
                    let record_key = format!("recovered:{cid}");
                    if state.clients.contains_key(&record_key) {
                        continue;
                    }
                    let mut record = ClientRecord::fresh(&record_key);
                    record.candidate_id = Some(cid);
                    record.student = Some(student_value);
                    record.logged_in = Some(false);
                    record.submitted = true;
                    record.score = Some(grading.final_score);
                    record.grading = Some(grading);
                    record.submitted_at = Some(now_iso());
                    record.progress = payload_progress(&paper);
                    record.login_order = Some(state.next_login_order);
                    state.next_login_order += 1;
                    state.clients.insert(record_key, record);
                    changed = true;
                }
            }
        }
        if changed {
            self.save_state();
            self.inner.emit(ServerEvent::Change);
        }
    }

    pub fn reset_exam(&self) -> Result<()> {
        {
            let mut state = self.inner.state.lock();
            if state.paper.is_none() {
                return Err(anyhow!("尚未导入试卷"));
            }
            state.clients.clear();
            state.force_logout_clients.clear();
            state.exam_id = Uuid::new_v4().to_string();
        }
        self.save_state();
        self.inner.emit(ServerEvent::Change);
        Ok(())
    }

    pub fn delete_paper(&self) {
        {
            let mut state = self.inner.state.lock();
            state.paper = None;
            state.paper_path = None;
            state.paper_file_name.clear();
            state.paper_subject.clear();
            state.paper_error.clear();
            state.clients.clear();
            state.force_logout_clients.clear();
            state.exam_id = Uuid::new_v4().to_string();
        }
        self.save_state();
        self.inner.emit(ServerEvent::Change);
    }

    pub fn paper_ready(&self) -> bool {
        self.inner.state.lock().paper.is_some()
    }

    pub fn exam_id(&self) -> String {
        self.inner.state.lock().exam_id.clone()
    }

    pub fn paper_file_name(&self) -> String {
        self.inner.state.lock().paper_file_name.clone()
    }

    pub fn client_count(&self) -> usize {
        self.inner.state.lock().clients.len()
    }

    pub fn set_client_last_seen(&self, client_id: &str, last_seen: i64) {
        if let Some(client) = self.inner.state.lock().clients.get_mut(client_id) {
            client.last_seen = last_seen;
        }
    }

    pub fn set_client_logged_in(&self, client_id: &str, logged_in: bool) {
        if let Some(client) = self.inner.state.lock().clients.get_mut(client_id) {
            client.logged_in = Some(logged_in);
        }
    }

    pub fn set_client_progress(&self, client_id: &str, progress: Value) {
        if let Some(client) = self.inner.state.lock().clients.get_mut(client_id) {
            client.progress = progress;
        }
    }

    pub fn client_student(&self, client_id: &str) -> Option<Value> {
        self.inner
            .state
            .lock()
            .clients
            .get(client_id)
            .and_then(|c| c.student.clone())
    }

    pub fn client_profile_ack(&self, client_id: &str) -> Option<u64> {
        self.inner
            .state
            .lock()
            .clients
            .get(client_id)
            .and_then(|c| c.profile_acknowledged_version)
    }

    pub fn has_client(&self, client_id: &str) -> bool {
        self.inner.state.lock().clients.contains_key(client_id)
    }

    fn result_file_path(
        results_dir: &Path,
        _client_id: &str,
        student: &Value,
        candidate_id: Option<&str>,
    ) -> PathBuf {
        let class_id = student.get("classId").and_then(Value::as_str).unwrap_or("");
        let name = student.get("name").and_then(Value::as_str).unwrap_or("");
        let student_id = student
            .get("studentId")
            .and_then(Value::as_str)
            .unwrap_or("");
        let cid = candidate_id.unwrap_or("");
        results_dir.join(class_id).join(format!(
            "{}-{}-{}-{}.sqlite3",
            safe_file_part(class_id),
            safe_file_part(name),
            safe_file_part(student_id),
            safe_file_part(cid)
        ))
    }

    pub fn dashboard(&self) -> Value {
        let now = now_millis();
        let (
            exam_id,
            has_paper,
            paper_file_name,
            paper_subject,
            paper_error,
            total_score,
            question_count,
            clients,
            addresses,
        ) = {
            let state = self.inner.state.lock();
            let question_count = state
                .paper
                .as_ref()
                .map(|p| all_questions(p).len())
                .unwrap_or(0);
            (
                state.exam_id.clone(),
                state.paper.is_some(),
                if state.paper.is_some() {
                    state.paper_file_name.clone()
                } else {
                    String::new()
                },
                state.paper_subject.clone(),
                state.paper_error.clone(),
                state.paper.as_ref().map(|p| p.total_score).unwrap_or(0.0),
                question_count,
                state.clients.values().cloned().collect::<Vec<_>>(),
                crate::lan::ipv4_networks()
                    .into_iter()
                    .map(|n| n.address)
                    .collect::<Vec<_>>(),
            )
        };
        let mut students: Vec<Value> = clients
            .into_iter()
            .map(|client| {
                let online = now - client.last_seen < 1800;
                let student = client.student.clone().unwrap_or_else(empty_object);
                let class_id = student
                    .get("classId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let name = student
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let student_id = student
                    .get("studentId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let lan_ip = client
                    .lan_ip
                    .clone()
                    .or_else(|| client.address.clone())
                    .unwrap_or_default();
                let logged_in =
                    online && client.student.is_some() && client.logged_in != Some(false);
                json!({
                    "clientId": client.client_id,
                    "candidateId": client.candidate_id,
                    "loginOrder": client.login_order,
                    "firstLoginAt": client.first_login_at,
                    "classId": class_id,
                    "name": name,
                    "studentId": student_id,
                    "online": online,
                    "registered": client.student.is_some(),
                    "loggedIn": logged_in,
                    "progress": client.progress,
                    "submitted": client.submitted,
                    "score": client.score,
                    "submittedAt": client.submitted_at,
                    "address": lan_ip,
                    "lanIp": lan_ip,
                })
            })
            .collect();
        students.sort_by(|a, b| {
            let get =
                |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            get(a, "classId")
                .cmp(&get(b, "classId"))
                .then_with(|| get(a, "studentId").cmp(&get(b, "studentId")))
                .then_with(|| get(a, "name").cmp(&get(b, "name")))
                .then_with(|| {
                    a.get("loginOrder")
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                        .cmp(&b.get("loginOrder").and_then(Value::as_u64).unwrap_or(0))
                })
        });
        json!({
            "examId": exam_id,
            "serverTime": now_iso(),
            "addresses": addresses,
            "httpPort": self.http_port(),
            "paperReady": has_paper,
            "paperName": paper_file_name,
            "paperSubject": paper_subject,
            "paperError": paper_error,
            "totalScore": total_score,
            "questionCount": question_count,
            "resultsDir": self.inner.results_dir.to_string_lossy(),
            "students": students,
        })
    }

    fn grading_for(&self, client: &ClientRecord) -> Option<GradingResult> {
        if !client.submitted {
            return None;
        }
        if let Some(grading) = &client.grading {
            return Some(grading.clone());
        }
        let paper = self.inner.state.lock().paper.clone()?;
        let student = client.student.as_ref()?;
        let file_path = Self::result_file_path(
            &self.inner.results_dir,
            &client.client_id,
            student,
            client.candidate_id.as_deref(),
        );
        if !file_path.exists() {
            return None;
        }
        let submission = read_submission(&file_path).ok()?;
        Some(grade_submission(&paper, &submission.answers))
    }

    pub fn export_grades(&self, directory: &Path) -> Result<Value> {
        let paper = self
            .inner
            .state
            .lock()
            .paper
            .clone()
            .ok_or_else(|| anyhow!("尚未导入试卷"))?;
        std::fs::create_dir_all(directory)?;
        let mut clients: Vec<ClientRecord> = self
            .inner
            .state
            .lock()
            .clients
            .values()
            .filter(|c| c.student.is_some())
            .cloned()
            .collect();
        clients.sort_by(|a, b| {
            let sa = a.student.as_ref().unwrap();
            let sb = b.student.as_ref().unwrap();
            let field =
                |s: &Value, k: &str| s.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let ida = field(sa, "studentId").parse::<u64>().ok();
            let idb = field(sb, "studentId").parse::<u64>().ok();
            field(sa, "classId")
                .cmp(&field(sb, "classId"))
                .then_with(|| ida.cmp(&idb))
                .then_with(|| field(sa, "studentId").cmp(&field(sb, "studentId")))
                .then_with(|| field(sa, "name").cmp(&field(sb, "name")))
                .then_with(|| a.login_order.unwrap_or(0).cmp(&b.login_order.unwrap_or(0)))
        });
        let mut students = Vec::new();
        for client in &clients {
            let s = client.student.as_ref().unwrap();
            let grading = self.grading_for(client);
            let types = paper
                .sections
                .iter()
                .map(|section| {
                    let ids: HashSet<&str> =
                        section.questions.iter().map(|q| q.id.as_str()).collect();
                    let details: Vec<_> = grading
                        .as_ref()
                        .map(|g| {
                            g.details
                                .iter()
                                .filter(|d| ids.contains(d.question_id.as_str()))
                                .collect()
                        })
                        .unwrap_or_default();
                    let correct = details.iter().filter(|d| d.earned == d.maximum).count();
                    let earned =
                        (details.iter().map(|d| d.earned).sum::<f64>() * 100.0).round() / 100.0;
                    let maximum: f64 = section.questions.iter().map(|q| q.score).sum();
                    ExportType {
                        label: section.label.clone(),
                        total: section.questions.len(),
                        correct,
                        incorrect: if grading.is_some() {
                            section.questions.len() - correct
                        } else {
                            0
                        },
                        earned,
                        maximum,
                    }
                })
                .collect();
            let score = client
                .score
                .or_else(|| grading.as_ref().map(|g| g.final_score));
            students.push(ExportStudent {
                class_id: s
                    .get("classId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                name: s
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                student_id: s
                    .get("studentId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                submitted: client.submitted,
                score,
                total_score: paper.total_score,
                types,
            });
        }
        let subject = self.inner.state.lock().paper_subject.clone();
        let analysis_path = directory.join("质量分析提示词与参考数据.docx");
        std::fs::write(
            &analysis_path,
            create_quality_analysis_docx(&subject, &students),
        )?;
        Ok(json!({
            "directory": directory.to_string_lossy(),
            "files": [Value::String(analysis_path.to_string_lossy().into_owned())],
            "analysisFile": analysis_path.to_string_lossy(),
        }))
    }

    fn has_submitted_locked(state: &ServerState, student: &Value) -> bool {
        let class_id = student.get("classId").and_then(Value::as_str).unwrap_or("");
        let name = student.get("name").and_then(Value::as_str).unwrap_or("");
        let student_id = student
            .get("studentId")
            .and_then(Value::as_str)
            .unwrap_or("");
        let candidate_id = student
            .get("candidateId")
            .and_then(Value::as_str)
            .unwrap_or("");
        state.clients.values().any(|client| {
            client.submitted
                && client
                    .student
                    .as_ref()
                    .map(|s| {
                        s.get("classId").and_then(Value::as_str).unwrap_or("") == class_id
                            && s.get("name").and_then(Value::as_str).unwrap_or("") == name
                            && s.get("studentId").and_then(Value::as_str).unwrap_or("")
                                == student_id
                            && (candidate_id.is_empty()
                                || client.candidate_id.as_deref() == Some(candidate_id))
                    })
                    .unwrap_or(false)
        })
    }

    pub fn has_submitted(&self, student: &Value) -> bool {
        Self::has_submitted_locked(&self.inner.state.lock(), student)
    }

    pub fn update_student_profile(
        &self,
        client_id: &str,
        field: &str,
        value: &Value,
    ) -> Result<UpdateProfileResult> {
        if !matches!(field, "name" | "studentId") {
            return Err(anyhow!("不支持的修改字段"));
        }
        let previous_student: Value;
        let next_student: Value;
        {
            let state = self.inner.state.lock();
            let Some(client) = state.clients.get(client_id) else {
                return Err(anyhow!("考生记录不存在"));
            };
            let Some(student) = &client.student else {
                return Err(anyhow!("考生记录不存在"));
            };
            previous_student = student.clone();
            let mut next = student.clone();
            if field == "name" {
                let clean: String = value
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect();
                if clean.is_empty() {
                    return Err(anyhow!("姓名不能为空"));
                }
                next["name"] = Value::String(clean);
            } else {
                let clean: String = value
                    .as_str()
                    .unwrap_or("")
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect();
                if clean.is_empty() || clean.len() > 2 || !clean.chars().all(|c| c.is_ascii_digit())
                {
                    return Err(anyhow!("学号须为 1～2 位数字"));
                }
                next["studentId"] = Value::String(format!("{:0>2}", clean));
            }
            next_student = next;
            let target_class = next_student
                .get("classId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let target_id = next_student
                .get("studentId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let target_name = next_student
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("");
            for (other_client_id, other) in &state.clients {
                if other_client_id == client_id {
                    continue;
                }
                let Some(os) = &other.student else { continue };
                if os.get("classId").and_then(Value::as_str).unwrap_or("") != target_class {
                    continue;
                }
                let other_id = os.get("studentId").and_then(Value::as_str).unwrap_or("");
                let other_name = os.get("name").and_then(Value::as_str).unwrap_or("");
                if field == "studentId" && other_id == target_id {
                    return Err(anyhow!(
                        "班级 {} 的学号 {} 已被考生“{}”使用，无法修改为重复学号；请直接修改该考生的姓名或更换学号",
                        target_class,
                        target_id,
                        other_name
                    ));
                }
                if other_id == target_id && other_name == target_name {
                    return Err(anyhow!(
                        "已存在班级、学号和姓名完全相同的其他考生记录，无法保存重复信息"
                    ));
                }
            }
        }
        let profile_version = {
            let state = self.inner.state.lock();
            state
                .clients
                .get(client_id)
                .and_then(|c| c.profile_version)
                .unwrap_or(1)
        };
        if next_student.get(field).and_then(Value::as_str)
            == previous_student.get(field).and_then(Value::as_str)
        {
            return Ok(UpdateProfileResult {
                value: json!({"ok": true, "unchanged": true, "student": next_student, "studentVersion": profile_version, "synced": true}),
                student_version: profile_version,
            });
        }

        let mut client_snapshot = self
            .inner
            .state
            .lock()
            .clients
            .get(client_id)
            .cloned()
            .unwrap();
        if client_snapshot.submitted {
            let old_path = Self::result_file_path(
                &self.inner.results_dir,
                client_id,
                &previous_student,
                client_snapshot.candidate_id.as_deref(),
            );
            let new_path = Self::result_file_path(
                &self.inner.results_dir,
                client_id,
                &next_student,
                client_snapshot.candidate_id.as_deref(),
            );
            if !old_path.exists() {
                return Err(anyhow!("未找到该考生提交的数据库文件"));
            }
            if new_path != old_path && new_path.exists() {
                return Err(anyhow!("目标数据库文件名已存在"));
            }
            let mut renamed = false;
            if new_path != old_path {
                std::fs::rename(&old_path, &new_path)?;
                renamed = true;
            }
            let next_typed: Student = crate::exam::student_from_json(&next_student);
            if let Err(error) = update_submission_student(&new_path, &next_typed) {
                if renamed {
                    let _ = std::fs::rename(&new_path, &old_path);
                }
                return Err(error);
            }
        }

        let next_version;
        let submitted;
        {
            let mut state = self.inner.state.lock();
            let client = state.clients.get_mut(client_id).unwrap();
            client.student = Some(next_student.clone());
            let version = client.profile_version.unwrap_or(1) + 1;
            client.profile_version = Some(version);
            next_version = version;
            submitted = client.submitted;
            client_snapshot = client.clone();
        }
        let _ = client_snapshot;
        self.inner.schedule_save();
        self.inner.emit(ServerEvent::Change);
        Ok(UpdateProfileResult {
            value: json!({
                "ok": true,
                "field": field,
                "previousStudent": previous_student,
                "student": next_student,
                "studentVersion": next_version,
                "submitted": submitted,
                "synced": false,
            }),
            student_version: next_version,
        })
    }

    pub async fn wait_for_profile_sync(
        &self,
        client_id: &str,
        version: u64,
        timeout_ms: u64,
    ) -> bool {
        let started = Instant::now();
        while started.elapsed().as_millis() < timeout_ms as u128 {
            let done = {
                let state = self.inner.state.lock();
                match state.clients.get(client_id) {
                    None => true,
                    Some(client) => client.profile_acknowledged_version.unwrap_or(0) >= version,
                }
            };
            if done {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    }

    pub fn delete_student(&self, client_id: &str) -> Result<Value> {
        {
            let mut state = self.inner.state.lock();
            let Some(client) = state.clients.remove(client_id) else {
                return Err(anyhow!("考生记录不存在或已删除"));
            };
            if client.submitted {
                if let Some(student) = &client.student {
                    let path = Self::result_file_path(
                        &self.inner.results_dir,
                        client_id,
                        student,
                        client.candidate_id.as_deref(),
                    );
                    let _ = std::fs::remove_file(path);
                }
            }
            state
                .force_logout_clients
                .insert(client_id.to_string(), client.student.clone());
        }
        self.inner.schedule_save();
        self.inner.emit(ServerEvent::Change);
        Ok(json!({"ok": true}))
    }

    fn evaluate_login_attempt_locked(
        state: &ServerState,
        student: &Value,
        lan_ip: &str,
    ) -> LoginDecision {
        let class_id = student.get("classId").and_then(Value::as_str).unwrap_or("");
        let name = student.get("name").and_then(Value::as_str).unwrap_or("");
        let student_id = student
            .get("studentId")
            .and_then(Value::as_str)
            .unwrap_or("");
        let mut matches: Vec<ClientRecord> = state
            .clients
            .values()
            .filter(|client| {
                client
                    .student
                    .as_ref()
                    .map(|s| {
                        s.get("classId").and_then(Value::as_str).unwrap_or("") == class_id
                            && s.get("name").and_then(Value::as_str).unwrap_or("") == name
                            && s.get("studentId").and_then(Value::as_str).unwrap_or("")
                                == student_id
                    })
                    .unwrap_or(false)
            })
            .cloned()
            .collect();
        if matches.is_empty() {
            return LoginDecision {
                allow: true,
                reason: String::new(),
                previous: None,
                resume_from: None,
            };
        }
        matches.sort_by_key(|c| c.login_order.unwrap_or(u64::MAX));
        let now = now_millis();
        let submitted = matches.iter().find(|c| c.submitted).cloned();
        let active = matches
            .iter()
            .find(|c| c.logged_in != Some(false) && now - c.last_seen < 1800)
            .cloned();
        let previous = matches.iter().max_by_key(|c| c.last_seen).cloned();
        let previous_ip = previous.as_ref().map(client_ip).unwrap_or_default();
        let reject = |reason: &str| LoginDecision {
            allow: false,
            reason: reason.to_string(),
            previous: previous.clone(),
            resume_from: None,
        };
        if let Some(prev) = submitted {
            let mut decision = reject("该考生已提交试卷，已拒绝重复登录。");
            decision.previous = Some(prev);
            return decision;
        }
        if let Some(prev) = active {
            let mut decision = reject("该考生正在考试中，已拒绝重复登录。");
            decision.previous = Some(prev);
            return decision;
        }
        if let Some(prev) = &previous {
            if previous_ip.is_empty() || previous_ip != lan_ip {
                return reject("本次登录 IP 与之前登录的 IP 不一致，已拒绝登录");
            }
            return LoginDecision {
                allow: true,
                reason: String::new(),
                previous: None,
                resume_from: Some(prev.clone()),
            };
        }
        reject("本次登录 IP 与之前登录的 IP 不一致，已拒绝登录")
    }

    fn identity_conflict_locked(state: &ServerState, student: &Value) -> Option<&'static str> {
        let class_id = student.get("classId").and_then(Value::as_str).unwrap_or("");
        let name = student.get("name").and_then(Value::as_str).unwrap_or("");
        let student_id = student
            .get("studentId")
            .and_then(Value::as_str)
            .unwrap_or("");
        let candidate_id = student
            .get("candidateId")
            .and_then(Value::as_str)
            .unwrap_or("");
        for client in state.clients.values() {
            let Some(cs) = &client.student else { continue };
            if !candidate_id.is_empty() && client.candidate_id.as_deref() == Some(candidate_id) {
                continue;
            }
            let same_name = cs.get("classId").and_then(Value::as_str).unwrap_or("") == class_id
                && cs.get("name").and_then(Value::as_str).unwrap_or("") == name;
            let same_id = cs.get("classId").and_then(Value::as_str).unwrap_or("") == class_id
                && cs.get("studentId").and_then(Value::as_str).unwrap_or("") == student_id;
            if same_name && !same_id {
                return Some("name");
            }
        }
        None
    }

    fn student_id_name_mismatch_locked(
        state: &ServerState,
        student: &Value,
        exclude_client_id: &str,
    ) -> Option<(String, &'static str, ClientRecord)> {
        let class_id = student.get("classId").and_then(Value::as_str).unwrap_or("");
        let name = student.get("name").and_then(Value::as_str).unwrap_or("");
        let student_id = student
            .get("studentId")
            .and_then(Value::as_str)
            .unwrap_or("");
        let candidate_id = student
            .get("candidateId")
            .and_then(Value::as_str)
            .unwrap_or("");
        let now = now_millis();
        let mut matches = Vec::new();
        for client in state.clients.values() {
            if client.client_id == exclude_client_id {
                continue;
            }
            if !candidate_id.is_empty() && client.candidate_id.as_deref() == Some(candidate_id) {
                continue;
            }
            let Some(cs) = &client.student else { continue };
            let cs_class = cs.get("classId").and_then(Value::as_str).unwrap_or("");
            let cs_id = cs.get("studentId").and_then(Value::as_str).unwrap_or("");
            let cs_name = cs.get("name").and_then(Value::as_str).unwrap_or("");
            if cs_class != class_id || cs_id != student_id || cs_name == name {
                continue;
            }
            let active = client.logged_in != Some(false) && now - client.last_seen < 1800;
            matches.push((client, cs_name, client.submitted, active));
        }
        matches
            .into_iter()
            .max_by_key(|(client, _, submitted, active)| {
                let priority = if *submitted {
                    2
                } else if *active {
                    1
                } else {
                    0
                };
                (priority, client.last_seen)
            })
            .map(|(client, cs_name, submitted, active)| {
                let status = if submitted {
                    "已提交试卷"
                } else if active {
                    "正在考试"
                } else {
                    "当前未在考试"
                };
                (cs_name.to_string(), status, client.clone())
            })
    }

    fn update_client_locked(&self, payload: &Value, address: &str, preserve_student: bool) {
        let client_id = payload
            .get("clientId")
            .and_then(Value::as_str)
            .unwrap_or("");
        if client_id.is_empty() {
            return;
        }
        let mut state = self.inner.state.lock();
        let mut existing = state.clients.get(client_id).cloned();
        let payload_candidate = payload
            .get("student")
            .and_then(|s| s.get("candidateId"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let candidate_id = payload_candidate
            .map(str::to_string)
            .or_else(|| existing.as_ref().and_then(|e| e.candidate_id.clone()))
            .unwrap_or_else(|| client_id.to_string());

        let has_student = payload.get("student").map(js_truthy).unwrap_or(false);
        if has_student {
            if let Some(existing_ref) = &existing {
                if let Some(prev_cid) = &existing_ref.candidate_id {
                    if prev_cid != &candidate_id {
                        if existing_ref.submitted {
                            let history_id = format!("history:{}", Uuid::new_v4());
                            let mut history = existing_ref.clone();
                            history.client_id = history_id.clone();
                            history.logged_in = Some(false);
                            history.last_seen = 0;
                            state.clients.insert(history_id, history);
                        }
                        existing = Some(ClientRecord::fresh(client_id));
                    }
                }
            }
            let previous_entry = state
                .clients
                .iter()
                .find(|(id, client)| {
                    id.as_str() != client_id
                        && client.candidate_id.as_deref() == Some(candidate_id.as_str())
                })
                .map(|(id, client)| (id.clone(), client.clone()));
            if let Some((prev_id, prev_client)) = previous_entry {
                let mut base_value = serde_json::to_value(
                    existing
                        .clone()
                        .unwrap_or_else(|| ClientRecord::fresh(client_id)),
                )
                .unwrap();
                let prev_value = serde_json::to_value(&prev_client).unwrap();
                merge_json_objects(&mut base_value, &prev_value);
                base_value["clientId"] = Value::String(client_id.to_string());
                if let Ok(merged) = serde_json::from_value::<ClientRecord>(base_value) {
                    existing = Some(merged);
                }
                state.clients.remove(&prev_id);
            }
        }

        let mut record = existing.unwrap_or_else(|| ClientRecord::fresh(client_id));
        if has_student {
            if !preserve_student || record.student.is_none() {
                let mut student = payload.get("student").cloned().unwrap_or_else(empty_object);
                if student.is_object() {
                    student["candidateId"] = Value::String(candidate_id.clone());
                }
                record.student = Some(student);
            }
            if record.candidate_id.as_deref().unwrap_or("").is_empty() {
                record.candidate_id = Some(candidate_id);
            }
            if record.profile_version.unwrap_or(0) == 0 {
                record.profile_version = Some(1);
            }
            record.logged_in = Some(true);
            if record.first_login_at.as_deref().unwrap_or("").is_empty() {
                record.first_login_at = Some(now_iso());
            }
            if record.login_order.unwrap_or(0) == 0 {
                record.login_order = Some(state.next_login_order);
                state.next_login_order += 1;
            }
        }
        if let Some(progress) = payload.get("progress").filter(|v| !v.is_null()) {
            record.progress = progress.clone();
        }
        if payload.get("submitted").and_then(Value::as_bool) == Some(true) {
            record.submitted = true;
        }
        record.last_seen = now_millis();
        let payload_lan_ip = payload
            .get("lanIp")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if let Some(lan_ip) = &payload_lan_ip {
            record.lan_ip = Some(lan_ip.clone());
        }
        record.address = Some(payload_lan_ip.unwrap_or_else(|| address.to_string()));
        state.clients.insert(client_id.to_string(), record);
        drop(state);
        self.inner.schedule_save();
    }

    pub async fn handle_api(
        &self,
        method: &str,
        path: &str,
        headers: &HashMap<String, String>,
        body: &[u8],
        remote_address: &str,
    ) -> (u16, Value) {
        let pathname = percent_decode(path.split('?').next().unwrap_or(path));
        match self
            .handle_api_inner(method, &pathname, headers, body, remote_address)
            .await
        {
            Ok(response) => response,
            Err(error) => (400, json!({"error": error.to_string()})),
        }
    }

    async fn handle_api_inner(
        &self,
        method: &str,
        pathname: &str,
        headers: &HashMap<String, String>,
        body: &[u8],
        remote_address: &str,
    ) -> Result<(u16, Value)> {
        let header = |name: &str| headers.get(name).map(String::as_str).unwrap_or("");
        if method == "GET" && pathname == "/api/health" {
            let state = self.inner.state.lock();
            return Ok((
                200,
                json!({"ok": true, "examId": state.exam_id, "paperReady": state.paper.is_some(), "name": "局域网考试服务端"}),
            ));
        }
        if method == "GET" && pathname == "/api/paper" {
            let state = self.inner.state.lock();
            let Some(paper) = &state.paper else {
                let msg = if state.paper_error.is_empty() {
                    "试卷尚未就绪"
                } else {
                    &state.paper_error
                };
                return Ok((503, json!({"error": msg})));
            };
            let mut value = serde_json::to_value(public_paper(paper))?;
            value["examId"] = Value::String(state.exam_id.clone());
            let fallback_name = state
                .paper_path
                .as_ref()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or("");
            value["paperName"] = Value::String(if state.paper_file_name.is_empty() {
                fallback_name.to_string()
            } else {
                state.paper_file_name.clone()
            });
            return Ok((200, value));
        }
        if method == "GET" && pathname == "/api/dashboard" {
            return Ok((200, self.dashboard()));
        }
        if method == "POST" && pathname == "/api/identity-check" {
            let payload: Value = serde_json::from_slice(body)?;
            let state = self.inner.state.lock();
            if payload.get("examId").and_then(Value::as_str) != Some(state.exam_id.as_str()) {
                return Ok((
                    409,
                    json!({"error": "服务端已开始新考试，请重新读取试卷", "examId": state.exam_id}),
                ));
            }
            let Some(student) = payload.get("student").filter(|s| s.is_object()) else {
                return Ok((400, json!({"error": "学生信息格式不正确"})));
            };
            let conflict = Self::identity_conflict_locked(&state, student)
                .map(Value::from)
                .unwrap_or(Value::Null);
            let exclude_client_id = payload
                .get("clientId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let mismatch = Self::student_id_name_mismatch_locked(&state, student, exclude_client_id)
                .map(|(registered_name, status_text, _)| {
                    json!({"name": registered_name, "status": status_text})
                })
                .unwrap_or(Value::Null);
            let lan_ip_raw = payload.get("lanIp").and_then(Value::as_str).unwrap_or("");
            let lan_ip = if lan_ip_raw.is_empty() {
                remote_address
            } else {
                lan_ip_raw
            };
            let decision = Self::evaluate_login_attempt_locked(&state, student, lan_ip);
            let rejection = if decision.allow {
                Value::Null
            } else {
                Value::String(decision.reason)
            };
            return Ok((200, json!({"conflict": conflict, "mismatch": mismatch, "rejection": rejection})));
        }
        if method == "POST" && pathname == "/api/submission-status" {
            let payload: Value = serde_json::from_slice(body)?;
            let state = self.inner.state.lock();
            if payload.get("examId").and_then(Value::as_str) != Some(state.exam_id.as_str()) {
                return Ok((
                    409,
                    json!({"error": "服务端已开始新考试，请重新读取试卷", "examId": state.exam_id}),
                ));
            }
            let Some(student) = payload.get("student") else {
                return Ok((400, json!({"error": "学生信息格式不正确"})));
            };
            if !valid_student(student) {
                return Ok((400, json!({"error": "学生信息格式不正确"})));
            }
            let submitted = Self::has_submitted_locked(&state, student);
            return Ok((200, json!({"submitted": submitted})));
        }
        if method == "POST" && pathname == "/api/login" {
            let mut payload: Value = serde_json::from_slice(body)?;
            let client_id = payload
                .get("clientId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let exam_id = self.exam_id();
            if payload.get("examId").and_then(Value::as_str) != Some(exam_id.as_str()) {
                return Ok((
                    409,
                    json!({"error": "服务端已开始新考试，请重新读取试卷", "examId": exam_id}),
                ));
            }
            let Some(student_value) = payload.get("student").filter(|s| s.is_object()).cloned()
            else {
                return Ok((400, json!({"error": "学生信息格式不正确"})));
            };
            if !valid_student(&student_value) {
                return Ok((400, json!({"error": "学生信息格式不正确"})));
            }
            if !self.paper_ready() {
                return Ok((503, json!({"error": "试卷尚未就绪"})));
            }
            if !client_id.is_empty() {
                self.inner
                    .state
                    .lock()
                    .force_logout_clients
                    .remove(&client_id);
            }
            let mut student = student_value;
            let lan_ip_raw = payload.get("lanIp").and_then(Value::as_str).unwrap_or("");
            let lan_ip = if lan_ip_raw.is_empty() {
                remote_address
            } else {
                lan_ip_raw
            }
            .trim()
            .to_string();
            if student
                .get("candidateId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .is_empty()
            {
                let fallback = if client_id.is_empty() {
                    Uuid::new_v4().to_string()
                } else {
                    client_id.clone()
                };
                student["candidateId"] = Value::String(fallback);
            }
            let decision = {
                let state = self.inner.state.lock();
                Self::evaluate_login_attempt_locked(&state, &student, &lan_ip)
            };
            if !decision.allow {
                let reason = decision.reason.clone();
                let previous = decision
                    .previous
                    .clone()
                    .unwrap_or_else(|| ClientRecord::fresh(""));
                let prev_ip = {
                    let ip = client_ip(&previous);
                    if ip.is_empty() {
                        "—".to_string()
                    } else {
                        ip
                    }
                };
                let details = json!({
                    "kind": "login-rejected",
                    "classId": student.get("classId").and_then(Value::as_str).unwrap_or(""),
                    "studentId": student.get("studentId").and_then(Value::as_str).unwrap_or(""),
                    "name": student.get("name").and_then(Value::as_str).unwrap_or(""),
                    "reason": reason,
                    "previous": {
                        "time": previous.first_login_at,
                        "ip": prev_ip,
                    },
                    "current": {
                        "time": now_iso(),
                        "ip": if lan_ip.is_empty() { "—" } else { &lan_ip },
                    },
                });
                self.inner.emit(ServerEvent::LoginRejected(details.clone()));
                return Ok((
                    409,
                    json!({"error": reason, "code": "DUPLICATE_LOGIN_REJECTED", "rejection": details}),
                ));
            }
            let resume_from = decision.resume_from.clone();
            if let Some(prev) = &resume_from {
                let cid = prev
                    .candidate_id
                    .clone()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| prev.client_id.clone());
                student["candidateId"] = Value::String(cid);
                payload["resume"] = Value::Bool(true);
            }
            if self.has_submitted(&student) {
                return Ok((409, json!({"error": "你已提交本场考试，不可重考"})));
            }
            if let Some((registered_name, status_text, previous)) =
                Self::student_id_name_mismatch_locked(&self.inner.state.lock(), &student, &client_id)
            {
                let attempted_name = student.get("name").and_then(Value::as_str).unwrap_or("");
                let student_id = student
                    .get("studentId")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let reason = format!(
                    "学号 {student_id} 已登记为“{registered_name}”（{status_text}），与本次姓名“{attempted_name}”不一致，已拒绝登录；请核对姓名或联系监考老师在服务端修改姓名/删除记录后重试"
                );
                let prev_ip = {
                    let ip = client_ip(&previous);
                    if ip.is_empty() {
                        "—".to_string()
                    } else {
                        ip
                    }
                };
                let details = json!({
                    "kind": "login-rejected",
                    "classId": student.get("classId").and_then(Value::as_str).unwrap_or(""),
                    "studentId": student_id,
                    "name": attempted_name,
                    "reason": reason,
                    "previous": {
                        "time": previous.first_login_at,
                        "ip": prev_ip,
                    },
                    "current": {
                        "time": now_iso(),
                        "ip": if lan_ip.is_empty() { "—" } else { &lan_ip },
                    },
                });
                self.inner.emit(ServerEvent::LoginRejected(details.clone()));
                return Ok((
                    409,
                    json!({"error": reason, "code": "STUDENT_ID_NAME_MISMATCH", "rejection": details}),
                ));
            }
            let conflict = Self::identity_conflict_locked(&self.inner.state.lock(), &student);
            let confirm = payload
                .get("confirmDuplicate")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if let Some(conflict) = conflict.filter(|_| !confirm && resume_from.is_none()) {
                return Ok((
                    409,
                    json!({"error": "需要确认重复考生信息", "conflict": conflict}),
                ));
            }
            payload["student"] = student;
            self.update_client_locked(&payload, remote_address, false);
            {
                let mut state = self.inner.state.lock();
                if let Some(record) = state.clients.get_mut(&client_id) {
                    if !lan_ip.is_empty() {
                        record.lan_ip = Some(lan_ip);
                    }
                }
            }
            self.inner.emit(ServerEvent::Change);
            let state = self.inner.state.lock();
            let record = state.clients.get(&client_id);
            return Ok((
                200,
                json!({
                    "ok": true,
                    "student": record.and_then(|r| r.student.clone()),
                    "studentVersion": record.and_then(|r| r.profile_version).unwrap_or(1),
                    "resumed": resume_from.is_some(),
                }),
            ));
        }
        if method == "POST" && pathname == "/api/heartbeat" {
            let payload: Value = serde_json::from_slice(body)?;
            let client_id = payload
                .get("clientId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let has_student = payload
                .get("student")
                .map(|v| !v.is_null())
                .unwrap_or(false);
            let force_info = self
                .inner
                .state
                .lock()
                .force_logout_clients
                .get(&client_id)
                .cloned();
            if let Some(force_student) = &force_info {
                if has_student || force_student.is_some() {
                    let exam_id = self.exam_id();
                    return Ok((
                        200,
                        json!({
                            "ok": true,
                            "forceLogout": true,
                            "student": force_student.clone().unwrap_or(Value::Null),
                            "examId": exam_id,
                        }),
                    ));
                }
            }
            if !has_student {
                if !client_id.is_empty() {
                    self.inner
                        .state
                        .lock()
                        .force_logout_clients
                        .remove(&client_id);
                }
                self.update_client_locked(&json!({"clientId": client_id, "lanIp": payload.get("lanIp").cloned().unwrap_or(Value::Null)}), remote_address, false);
                return Ok((200, json!({"ok": true})));
            }
            let exam_id = self.exam_id();
            if payload.get("examId").and_then(Value::as_str) != Some(exam_id.as_str()) {
                return Ok((
                    409,
                    json!({"error": "服务端已开始新考试，请重新读取试卷", "examId": exam_id}),
                ));
            }
            self.update_client_locked(&payload, remote_address, true);
            let payload_version = payload
                .get("studentVersion")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            {
                let mut state = self.inner.state.lock();
                if let Some(client) = state.clients.get_mut(&client_id) {
                    if payload_version >= client.profile_version.unwrap_or(1) {
                        client.profile_acknowledged_version = Some(payload_version);
                    }
                }
            }
            let state = self.inner.state.lock();
            let client = state.clients.get(&client_id);
            return Ok((
                200,
                json!({
                    "ok": true,
                    "student": client.and_then(|c| c.student.clone()),
                    "studentVersion": client.and_then(|c| c.profile_version).unwrap_or(1),
                    "submitted": client.map(|c| c.submitted).unwrap_or(false),
                }),
            ));
        }
        if method == "POST" && pathname == "/api/logout" {
            let payload: Value = serde_json::from_slice(body)?;
            let client_id = payload
                .get("clientId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let exam_id = self.exam_id();
            if payload.get("examId").and_then(Value::as_str) != Some(exam_id.as_str()) {
                return Ok((
                    409,
                    json!({"error": "服务端已开始新考试，请重新读取试卷", "examId": exam_id}),
                ));
            }
            {
                let mut state = self.inner.state.lock();
                if !client_id.is_empty() {
                    state.force_logout_clients.remove(&client_id);
                }
                if let Some(client) = state.clients.get_mut(&client_id) {
                    client.logged_in = Some(false);
                    client.last_seen = now_millis();
                    client.address = Some(remote_address.to_string());
                }
            }
            self.inner.schedule_save();
            self.inner.emit(ServerEvent::Change);
            return Ok((200, json!({"ok": true})));
        }
        if method == "PUT" && pathname.starts_with("/api/results/") {
            let class_part = &pathname["/api/results/".len()..];
            if class_part.len() == 4 && class_part.chars().all(|c| c.is_ascii_digit()) {
                if !self.paper_ready() {
                    return Ok((503, json!({"error": "试卷尚未就绪"})));
                }
                let current_exam = self.exam_id();
                if header("x-exam-id") != current_exam {
                    return Ok((
                        409,
                        json!({"error": "不能提交到其他考试批次", "examId": current_exam}),
                    ));
                }
                if body.len() > 50 * 1024 * 1024 {
                    return Ok((400, json!({"error": "请求内容过大"})));
                }
                let class_dir = self.inner.results_dir.join(class_part);
                std::fs::create_dir_all(&class_dir)?;
                let temporary =
                    class_dir.join(format!(".upload-{}-{:x}.tmp", now_millis(), rand_u32()));
                std::fs::write(&temporary, body)?;
                let _guard = TempFileGuard(temporary.clone());
                let submission = read_submission(&temporary)?;
                if submission.student.class_id != class_part {
                    return Ok((400, json!({"error": "提交班级与目录不一致"})));
                }
                if submission.exam_id != current_exam {
                    return Ok((400, json!({"error": "提交试卷与当前考试批次不一致"})));
                }
                let client_header = header("x-exam-client");
                let candidate_header = header("x-candidate-id");
                let client = self.inner.state.lock().clients.get(client_header).cloned();
                let Some(client) =
                    client.filter(|c| c.candidate_id.as_deref() == Some(candidate_header))
                else {
                    return Ok((400, json!({"error": "提交考生标识与登录身份不一致"})));
                };
                if submission.student.candidate_id != candidate_header {
                    return Ok((400, json!({"error": "提交考生标识与登录身份不一致"})));
                }
                if client.submitted {
                    return Ok((400, json!({"error": "该考生已经提交，不能覆盖原成绩"})));
                }
                let paper = self.inner.state.lock().paper.clone().unwrap();
                let result = grade_submission(&paper, &submission.answers);
                save_grades(&temporary, &result)?;
                let destination = Self::result_file_path(
                    &self.inner.results_dir,
                    client_header,
                    &json!({
                        "classId": submission.student.class_id,
                        "name": submission.student.name,
                        "studentId": submission.student.student_id,
                    }),
                    Some(candidate_header),
                );
                std::fs::copy(&temporary, &destination)?;
                {
                    let mut state = self.inner.state.lock();
                    if let Some(stored) = state.clients.get_mut(client_header) {
                        stored.submitted = true;
                        stored.score = Some(result.final_score);
                        stored.grading = Some(result.clone());
                        stored.submitted_at = Some(now_iso());
                        stored.progress = payload_progress(&paper);
                    }
                }
                self.inner.schedule_save();
                self.inner.emit(ServerEvent::Change);
                return Ok((200, json!({"ok": true, "finalScore": result.final_score})));
            }
        }
        Ok((404, json!({"error": "接口不存在"})))
    }

    pub fn http_port(&self) -> u16 {
        self.inner.http_port.load(Ordering::Relaxed)
    }

    pub async fn start(&self) -> Result<()> {
        const PORT_TRY_COUNT: u16 = 100;
        let mut bound = None;
        let mut last_error = None;
        for offset in 0..PORT_TRY_COUNT {
            let port = HTTP_PORT + offset;
            match TcpListener::bind(("0.0.0.0", port)).await {
                Ok(listener) => {
                    bound = Some((listener, port));
                    break;
                }
                Err(error) => last_error = Some(error),
            }
        }
        let Some((listener, bound_port)) = bound else {
            let detail = last_error
                .map(|e| e.to_string())
                .unwrap_or_else(|| "未知错误".to_string());
            return Err(anyhow!(
                "端口 {}-{} 均不可用，无法启动服务：{}",
                HTTP_PORT,
                HTTP_PORT + PORT_TRY_COUNT - 1,
                detail
            ));
        };
        self.inner.http_port.store(bound_port, Ordering::Relaxed);
        let mut stop_rx = self.inner.stop_tx.subscribe();
        let weak = Arc::downgrade(&self.inner);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop_rx.changed() => break,
                    accepted = listener.accept() => {
                        let Ok((stream, remote)) = accepted else { continue };
                        let Some(inner) = weak.upgrade() else { break };
                        let remote_address = remote.ip().to_canonical().to_string();
                        tokio::spawn(async move {
                            let service = ExamService { inner };
                            let io = TokioIo::new(stream);
                            let service_fn = service_fn(move |req: Request<Incoming>| {
                                let service = service.clone();
                                let remote_address = remote_address.clone();
                                async move { Ok::<_, hyper::Error>(service.serve_http(req, remote_address).await) }
                            });
                            let _ = http1::Builder::new().keep_alive(true).serve_connection(io, service_fn).await;
                        });
                    }
                }
            }
        });

        if let Ok(udp) = bind_udp_socket(SERVER_UDP_PORT) {
            let socket = Arc::new(udp);
            let recv_socket = socket.clone();
            let mut stop_udp = self.inner.stop_tx.subscribe();
            let weak_recv = Arc::downgrade(&self.inner);
            tokio::spawn(async move {
                let mut buffer = vec![0u8; 65536];
                loop {
                    tokio::select! {
                        _ = stop_udp.changed() => break,
                        result = recv_socket.recv_from(&mut buffer) => {
                            let Ok((len, remote)) = result else { continue };
                            let Some(message) = parse_protocol_message(&buffer[..len]) else { continue };
                            if message.get("kind").and_then(Value::as_str) == Some("hello") {
                                send_udp(&recv_socket, &json!({"kind": "server", "httpPort": bound_port}), &remote.ip().to_canonical().to_string(), remote.port()).await;
                                if let (Some(inner), Some(client_id)) = (weak_recv.upgrade(), message.get("clientId").and_then(Value::as_str)) {
                                    let mut state = inner.state.lock();
                                    if let Some(client) = state.clients.get_mut(client_id) {
                                        let lan_ip = message.get("lanIp").and_then(Value::as_str).unwrap_or("");
                                        client.address = Some(if lan_ip.is_empty() { remote.ip().to_string() } else { lan_ip.to_string() });
                                        if !lan_ip.is_empty() {
                                            client.lan_ip = Some(lan_ip.to_string());
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            });
            let scan_socket = socket;
            let mut stop_scan = self.inner.stop_tx.subscribe();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_millis(500));
                loop {
                    tokio::select! {
                        _ = stop_scan.changed() => break,
                        _ = interval.tick() => {
                            for (host, port) in broadcast_targets(CLIENT_UDP_PORT) {
                                send_udp(&scan_socket, &json!({"kind": "scan", "httpPort": bound_port}), &host, port).await;
                            }
                        }
                    }
                }
            });
        }
        Ok(())
    }

    async fn serve_http(
        &self,
        req: Request<Incoming>,
        remote_address: String,
    ) -> Response<Full<Bytes>> {
        let method = req.method().as_str().to_string();
        let path = req.uri().path().to_string();
        let headers: HashMap<String, String> = req
            .headers()
            .iter()
            .map(|(k, v)| {
                (
                    k.as_str().to_ascii_lowercase(),
                    v.to_str().unwrap_or("").to_string(),
                )
            })
            .collect();
        let too_large = headers
            .get("content-length")
            .and_then(|s| s.parse::<usize>().ok())
            .map(|n| n > 50 * 1024 * 1024)
            .unwrap_or(false);
        let (status, value) = if too_large {
            (400, json!({"error": "请求内容过大"}))
        } else {
            match req.into_body().collect().await {
                Ok(collected) => {
                    let bytes = collected.to_bytes();
                    self.handle_api(&method, &path, &headers, &bytes, &remote_address)
                        .await
                }
                Err(error) => (400, json!({"error": error.to_string()})),
            }
        };
        let body = serde_json::to_vec(&value)
            .unwrap_or_else(|_| "{\"error\":\"序列化失败\"}".as_bytes().to_vec());
        Response::builder()
            .status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK))
            .header("Content-Type", "application/json; charset=utf-8")
            .header("Content-Length", body.len().to_string())
            .header("Access-Control-Allow-Origin", "*")
            .body(Full::new(Bytes::from(body)))
            .unwrap()
    }
}

struct TempFileGuard(PathBuf);
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

struct LoginDecision {
    allow: bool,
    reason: String,
    previous: Option<ClientRecord>,
    resume_from: Option<ClientRecord>,
}

fn now_millis() -> i64 {
    Utc::now().timestamp_millis()
}

fn rand_u32() -> u32 {
    Uuid::new_v4().as_u128() as u32
}

fn safe_file_part(value: &str) -> String {
    value
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
                || (c as u32) < 0x20
            {
                '_'
            } else {
                c
            }
        })
        .collect()
}

fn client_ip(client: &ClientRecord) -> String {
    if let Some(ip) = client.lan_ip.as_deref().filter(|s| !s.is_empty()) {
        return ip.to_string();
    }
    if let Some(ip) = client
        .student
        .as_ref()
        .and_then(|s| s.get("ip"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        return ip.to_string();
    }
    client.address.clone().unwrap_or_default()
}

fn valid_student(student: &Value) -> bool {
    let class_id = student.get("classId").and_then(Value::as_str).unwrap_or("");
    let name = student.get("name").and_then(Value::as_str).unwrap_or("");
    let student_id = student
        .get("studentId")
        .and_then(Value::as_str)
        .unwrap_or("");
    class_id.len() == 4
        && class_id.chars().all(|c| c.is_ascii_digit())
        && !name.is_empty()
        && student_id.len() == 2
        && student_id.chars().all(|c| c.is_ascii_digit())
}

fn payload_progress(paper: &Paper) -> Value {
    let mut map = Map::new();
    for section in &paper.sections {
        let len = section.questions.len();
        map.insert(
            section.key.clone(),
            json!({
                "answered": len,
                "total": len,
                "flags": vec![true; len],
            }),
        );
    }
    Value::Object(map)
}

fn merge_json_objects(target: &mut Value, source: &Value) {
    if let (Some(t), Some(s)) = (target.as_object_mut(), source.as_object()) {
        for (k, v) in s {
            if !matches!(v, Value::Null) {
                t.insert(k.clone(), v.clone());
            }
        }
    }
}
