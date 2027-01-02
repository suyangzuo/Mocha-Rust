use mocha_core::client::ClientService;
use mocha_core::docx::unzip_stored_entries;
use mocha_core::exam::{
    create_submission_database, grade_submission, read_submission, save_grades,
    update_submission_student, Student,
};
use mocha_core::internet::check_internet_with;
use mocha_core::lan::{http_request_json, http_request_raw};
use mocha_core::paper::{all_questions, parse_paper, public_paper, Paper};
use mocha_core::server::{ExamService, ServerEvent};
use mocha_core::window_state::{
    load_window_state, restore_window_bounds, write_window_state, Rect, WindowState,
};
use rusqlite::Connection;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use uuid::Uuid;

const SAMPLE: &str = include_str!("../../../测试试卷.md");

fn sample_paper_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../测试试卷.md")
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(prefix: &str) -> Self {
        let path = std::env::temp_dir().join(format!("{prefix}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sample_paper() -> Paper {
    parse_paper(SAMPLE).expect("sample paper parses")
}

fn clean_part(part: &str) -> String {
    part.split('|')
        .next()
        .unwrap_or("")
        .replace(['[', ']'], "")
        .trim()
        .to_string()
}

fn node_paper_copy(dir: &Path) -> PathBuf {
    let converted: Vec<String> = SAMPLE
        .lines()
        .map(|line| {
            if line.contains("<!-- 答案") {
                line.replace('[', "<").replace(']', ">")
            } else {
                line.to_string()
            }
        })
        .collect();
    let path = dir.join("node-paper.md");
    std::fs::write(&path, converted.join("\n")).unwrap();
    path
}

fn correct_answers(paper: &Paper) -> Map<String, Value> {
    let mut answers = Map::new();
    for q in all_questions(paper) {
        let answer = match q.question_type.as_str() {
            "multiple" => Value::Array(
                q.answer
                    .as_deref()
                    .unwrap_or("")
                    .chars()
                    .map(|c| Value::String(c.to_string()))
                    .collect(),
            ),
            "blank" => Value::Array(
                q.blank_answers
                    .iter()
                    .map(|s| clean_part(s))
                    .map(Value::String)
                    .collect(),
            ),
            "essay" => {
                let keywords: Vec<String> =
                    q.keywords.iter().map(|group| clean_part(group)).collect();
                Value::Array(vec![Value::String(keywords.join(" "))])
            }
            _ => Value::String(q.answer.clone().unwrap_or_default()),
        };
        answers.insert(q.id.clone(), answer);
    }
    answers
}

async fn login_http(
    client_id: &str,
    student: &Value,
    lan_ip: &str,
    confirm: bool,
    exam_id: &str,
) -> Result<Value, String> {
    http_request_json(
        "127.0.0.1",
        "/api/login",
        "POST",
        Some(&json!({
            "clientId": client_id,
            "lanIp": lan_ip,
            "student": student,
            "examId": exam_id,
            "confirmDuplicate": confirm,
        })),
        &[],
        3000,
    )
    .await
}

async fn heartbeat_http(body: &Value) -> Result<Value, String> {
    http_request_json("127.0.0.1", "/api/heartbeat", "POST", Some(body), &[], 3000).await
}

async fn upload_db(
    path: &Path,
    class_id: &str,
    client_id: &str,
    exam_id: &str,
    candidate_id: &str,
) -> Result<Value, String> {
    let body = std::fs::read(path).unwrap();
    let headers = [
        ("Content-Type".into(), "application/octet-stream".into()),
        ("X-Exam-Client".into(), client_id.into()),
        ("X-Exam-Id".into(), exam_id.into()),
        ("X-Candidate-Id".into(), candidate_id.into()),
    ];
    let raw = http_request_raw(
        "127.0.0.1",
        &format!("/api/results/{class_id}"),
        "PUT",
        &headers,
        Some(body),
        10000,
    )
    .await?;
    Ok(serde_json::from_slice(&raw).unwrap())
}

#[test]
fn paper_parser_and_sanitization_match_baseline() {
    let paper = sample_paper();
    let keys: Vec<&str> = paper.sections.iter().map(|s| s.key.as_str()).collect();
    assert_eq!(keys, vec!["single", "judge", "blank", "essay"]);
    let counts: Vec<usize> = paper.sections.iter().map(|s| s.questions.len()).collect();
    assert_eq!(counts, vec![20, 20, 20, 2]);
    assert_eq!(all_questions(&paper).len(), 62);
    assert_eq!(paper.total_score, 100.0);
    assert!(paper.sections[2]
        .questions
        .iter()
        .all(|q| q.score == 2.0 && q.blank_count == 2));
    assert!(paper.sections[3]
        .questions
        .iter()
        .all(|q| q.score == 10.0 && q.blank_count == 1));

    let public_json = serde_json::to_string(&public_paper(&paper)).unwrap();
    assert!(!public_json.contains("answer"));
    assert!(!public_json.contains("keywords"));
    assert!(!public_json.contains("<!--"));

    let list_paper = parse_paper("- 判断题\n  - 第一个判断陈述\n    <!-- 答案：对 -->\n  - 第二个判断陈述\n    <!-- 答案：错 -->").unwrap();
    assert_eq!(list_paper.sections[0].questions.len(), 2);
    assert_eq!(list_paper.sections[0].questions[1].text, "第二个判断陈述");

    assert!(
        parse_paper("## 单选题\n1. 没有括号\n A. 甲\n B. 乙\n <!-- 答案：A -->")
            .unwrap_err()
            .to_string()
            .contains("一对配对圆括号")
    );
    assert!(parse_paper("## 填空题\n1. 没有空位\n <!-- 答案：甲 -->")
        .unwrap_err()
        .to_string()
        .contains("配对圆括号或连续下划线"));
    assert!(
        parse_paper("## 判断题\n1. 题（ ）\n <!-- 答案：对 -->\n <!-- 分值：-1 -->")
            .unwrap_err()
            .to_string()
            .contains("分值无效")
    );
    assert!(parse_paper("   ")
        .unwrap_err()
        .to_string()
        .contains("试卷内容为空"));
    assert!(parse_paper("一些说明\n没有题")
        .unwrap_err()
        .to_string()
        .contains("未识别到任何题目"));
}

#[test]
fn paper_parser_supports_section_score_multiline_blank_and_inline_keywords() {
    let paper = parse_paper(
        "## 一.单选题(单题分值:1.5)\n1. 选择一个正确项（ ）。\n A. 甲\n B. 乙\n <!-- 答案：A -->\n\
         ## 一、判断题(单题分值：0.5)\n1. 这是一个判断题（ ）。\n <!-- 答案：对 -->\n\
         ## 三.填空题（单题分值：4）\n1. 第一空____，第二空____。\n <!-- 答案：foo -->\n <!-- 答案：bar|baz -->\n\
         ## 简答题\n1. 简述要点。\n <!-- 答案：要点包括（归档）和(静态|快照)以及（动态[更新]）。 -->\n",
    )
    .unwrap();
    assert_eq!(paper.sections.len(), 4);
    assert_eq!(paper.sections[0].label, "单选题");
    assert_eq!(paper.sections[0].questions[0].score, 1.5);
    assert_eq!(paper.sections[1].questions[0].score, 0.5);
    let blank = &paper.sections[2].questions[0];
    assert_eq!(blank.score, 4.0);
    assert_eq!(blank.blank_answers, vec!["foo", "bar|baz"]);
    assert_eq!(blank.blank_count, 2);
    assert_eq!(
        paper.sections[3].questions[0].keywords,
        vec!["归档", "静态|快照", "动态[更新]"]
    );
    assert_eq!(paper.total_score, 1.5 + 0.5 + 4.0 + 10.0);

    for bad in [
        "## 单选题（单题分值：0）\n1. 题（ ）\n A. 甲\n B. 乙\n <!-- 答案：A -->",
        "## 单选题（单题分值：abc）\n1. 题（ ）\n A. 甲\n B. 乙\n <!-- 答案：A -->",
        "## 单选题（单题分值：-2）\n1. 题（ ）\n A. 甲\n B. 乙\n <!-- 答案：A -->",
    ] {
        assert!(parse_paper(bad).is_err(), "应拒绝无效分值：{bad}");
    }
    assert!(parse_paper(
        "## 填空题（单题分值：2）\n1. 第一空____，第二空____。\n <!-- 答案：只有一个 -->"
    )
    .is_err());
    assert!(parse_paper("## 简答题（单题分值：10）\n1. 简述要点。\n <!-- 答案：没有括号关键词 -->")
        .is_err());
}

#[test]
fn grading_rules_match_baseline() {
    let paper = parse_paper("## 填空题（单题分值：4）\n1. 执行命令____完成安装，执行命令____更新。\n   <!-- 答案：[-]install|[-]setup -->\n   <!-- 答案：[-]update -->\n## 简答题（单题分值：10）\n1. 列举两个常见的发行版系列。\n   <!-- 答案：（Debian）或（Fedora） -->\n").unwrap();
    let earned_blank = |v: Value| {
        grade_submission(&paper, &Map::from_iter([("blank-1".into(), v)])).details[0].earned
    };
    assert_eq!(earned_blank(json!(["INSTALL", "UPDATE"])), 4.0);
    assert_eq!(earned_blank(json!(["-setup", "update"])), 4.0);
    assert_eq!(earned_blank(json!(["setup", "-update"])), 4.0);
    assert_eq!(earned_blank(json!(["setup", "wrong"])), 2.0);
    assert_eq!(earned_blank(json!(["install setup", "update"])), 2.0);
    assert_eq!(
        grade_submission(
            &paper,
            &Map::from_iter([("essay-1".into(), json!(["dEbIaN 和 fEdOrA"]))])
        )
        .details[1]
            .earned,
        10.0
    );

    let essay = parse_paper("## 简答题（单题分值：10）\n1. 说明进程查看方式的特点。\n   <!-- 答案：（归档）（静态|快照）（动态[更新]）（HTTP） -->\n").unwrap();
    let ee = |text: &str| {
        grade_submission(&essay, &Map::from_iter([("essay-1".into(), json!([text]))])).details[0]
            .earned
    };
    assert_eq!(ee("先归档日志，使用快照方式，并且支持动态http"), 10.0);
    assert_eq!(ee("先归档日志，使用静态方式，支持动态更新和Http协议"), 10.0);
    assert_eq!(ee("先归档日志，使用快照方式"), 5.0);
    assert_eq!(ee("只有无关内容"), 0.0);

    let opt = parse_paper("## 填空题（单题分值：2）\n1. 删除文件可执行____。\n <!-- 答案：[-]rm -->\n## 简答题（单题分值：4）\n1. 说明隔离特性。\n <!-- 答案：提供（沙箱[隔离]） -->\n").unwrap();
    assert_eq!(
        grade_submission(&opt, &Map::from_iter([("blank-1".into(), json!(["rm"]))])).details[0]
            .earned,
        2.0
    );
    assert_eq!(
        grade_submission(&opt, &Map::from_iter([("blank-1".into(), json!(["-rm"]))])).details[0]
            .earned,
        2.0
    );
    assert_eq!(
        grade_submission(&opt, &Map::from_iter([("essay-1".into(), json!(["有沙箱"]))])).details[1]
            .earned,
        4.0
    );
    assert_eq!(
        grade_submission(&opt, &Map::from_iter([("essay-1".into(), json!(["有沙箱隔离"]))]))
            .details[1]
            .earned,
        4.0
    );
    let angle = parse_paper(
        "## 填空题（单题分值：2）\n1. 填空____。\n <!-- 答案：a<b> -->\n",
    )
    .unwrap();
    assert_eq!(
        grade_submission(&angle, &Map::from_iter([("blank-1".into(), json!(["ab"]))])).details[0]
            .earned,
        0.0
    );
    assert_eq!(
        grade_submission(&angle, &Map::from_iter([("blank-1".into(), json!(["a<b>"]))])).details[0]
            .earned,
        2.0
    );

    let multiple = parse_paper(
        "## 多选题（单题分值：1）\n1. 选择两个正确选项\n A. 甲\n B. 乙\n <!-- 答案：AB -->",
    )
    .unwrap();
    assert_eq!(
        grade_submission(
            &multiple,
            &Map::from_iter([("multiple-1".into(), json!(["A"]))])
        )
        .details[0]
            .earned,
        0.0
    );

    let sample = sample_paper();
    let mut answers = correct_answers(&sample);
    answers.insert("blank-1".into(), json!(["错误", "xzf"]));
    answers.insert("essay-1".into(), json!(["归档 静态"]));
    let result = grade_submission(&sample, &answers);
    assert_eq!(
        result
            .details
            .iter()
            .find(|d| d.question_id == "blank-1")
            .unwrap()
            .earned,
        1.0
    );
    assert_eq!(
        result
            .details
            .iter()
            .find(|d| d.question_id == "essay-1")
            .unwrap()
            .earned,
        6.67
    );
    assert_eq!(result.final_score, 96);
}

#[test]
fn sqlite_and_docx_roundtrip_match_baseline() {
    let temp = TempDir::new("mocha-sqlite-docx");
    let paper = sample_paper();
    let file = temp.path().join("2401-张三-01.sqlite3");
    let student = Student {
        candidate_id: "candidate-test-01".into(),
        class_id: "2401".into(),
        name: "张三".into(),
        student_id: "01".into(),
        ip: Some("192.168.1.10".into()),
    };
    create_submission_database(
        &file,
        &paper,
        "test-exam",
        &student,
        &correct_answers(&paper),
    )
    .unwrap();
    let submission = read_submission(&file).unwrap();
    assert_eq!(submission.student.name, "张三");
    assert_eq!(submission.student.ip.as_deref(), Some("192.168.1.10"));
    assert_eq!(submission.exam_id, "test-exam");
    let result = grade_submission(&paper, &submission.answers);
    assert_eq!(result.final_score, 100);
    save_grades(&file, &result).unwrap();
    let conn = Connection::open(&file).unwrap();
    let final_score: i64 = conn
        .query_row("SELECT final_score FROM summary", [], |r| r.get(0))
        .unwrap();
    let ip_meta: String = conn
        .query_row(
            "SELECT value FROM metadata WHERE key = 'ip_address'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(final_score, 100);
    assert_eq!(ip_meta, "192.168.1.10");
    drop(conn);

    let mut renamed = student.clone();
    renamed.name = "李四".into();
    renamed.student_id = "03".into();
    update_submission_student(&file, &renamed).unwrap();
    let updated = read_submission(&file).unwrap();
    assert_eq!(updated.student.name, "李四");
    assert_eq!(updated.student.student_id, "03");
}

#[test]
fn window_state_and_internet_helpers_match_baseline() {
    let work = Rect {
        x: 0.0,
        y: 0.0,
        width: 1920.0,
        height: 1040.0,
    };
    assert_eq!(
        restore_window_bounds(None, work, 1800.0, 900.0, 1.0, 1.0),
        Rect {
            x: 60.0,
            y: 70.0,
            width: 1800.0,
            height: 900.0
        }
    );
    let restored = restore_window_bounds(
        Some(&WindowState {
            x: 5000.0,
            y: -500.0,
            width: 2500.0,
            height: 1200.0,
            is_maximized: false,
        }),
        Rect {
            x: 0.0,
            y: 0.0,
            width: 1600.0,
            height: 860.0,
        },
        1800.0,
        900.0,
        1080.0,
        700.0,
    );
    assert_eq!(
        restored,
        Rect {
            x: 0.0,
            y: 0.0,
            width: 1600.0,
            height: 860.0
        }
    );

    let temp = TempDir::new("mocha-window-state");
    let file = temp.path().join("window-state.json");
    let state = WindowState {
        x: 100.0,
        y: 120.0,
        width: 1400.0,
        height: 850.0,
        is_maximized: true,
    };
    write_window_state(&file, &state);
    assert_eq!(load_window_state(&file), Some(state));
    std::fs::write(&file, "{broken").unwrap();
    assert_eq!(load_window_state(&file), None);

    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let ok = check_internet_with(
            &["primary.invalid", "backup.invalid"],
            100,
            |host, _| async move { host == "backup.invalid" },
        )
        .await;
        assert!(ok);
        let fail =
            check_internet_with(&["a.invalid", "b.invalid"], 100, |_, _| async { false }).await;
        assert!(!fail);
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn server_http_sqlite_docx_and_state_flow_end_to_end() {
    let temp = TempDir::new("mocha-server-main");
    let results_dir = temp.path().join("results");
    let service = ExamService::with_state_path(
        results_dir.clone(),
        temp.path().join(".exam-state.json"),
        Some(&sample_paper_path()),
        None,
    );
    service.start().await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let health = http_request_json("127.0.0.1", "/api/health", "GET", None, &[], 2000)
        .await
        .unwrap();
    assert_eq!(health["paperReady"], true);
    let paper_value = http_request_json("127.0.0.1", "/api/paper", "GET", None, &[], 2000)
        .await
        .unwrap();
    assert_eq!(paper_value["paperName"], "测试试卷.md");
    assert!(!serde_json::to_string(&paper_value)
        .unwrap()
        .contains("answer"));
    let exam_id = paper_value["examId"].as_str().unwrap().to_string();

    let student = json!({"candidateId": "candidate-test-01", "classId": "2401", "name": "张三", "studentId": "01"});
    let client_id = "test-client-01";
    let login = login_http(client_id, &student, "127.0.0.1", false, &exam_id)
        .await
        .unwrap();
    assert_eq!(login["studentVersion"], 1);
    heartbeat_http(&json!({"clientId": client_id, "student": student, "examId": exam_id, "progress": {"single": {"answered": 1, "total": 2}}})).await.unwrap();

    let private = sample_paper();
    let file = temp.path().join("submission.sqlite3");
    create_submission_database(
        &file,
        &private,
        &exam_id,
        &mocha_core::exam::student_from_json(&student),
        &correct_answers(&private),
    )
    .unwrap();
    let upload = upload_db(&file, "2401", client_id, &exam_id, "candidate-test-01")
        .await
        .unwrap();
    assert_eq!(upload["finalScore"], 100);

    let result_file = results_dir
        .join("2401")
        .join("2401-张三-01-candidate-test-01.sqlite3");
    assert!(result_file.exists());
    assert_eq!(read_submission(&result_file).unwrap().student.name, "张三");
    let dashboard = http_request_json("127.0.0.1", "/api/dashboard", "GET", None, &[], 2000)
        .await
        .unwrap();
    assert_eq!(dashboard["students"][0]["submitted"], true);
    assert_eq!(dashboard["students"][0]["score"], 100);
    assert_eq!(
        dashboard["students"][0]["progress"]["single"]["answered"],
        20
    );
    assert_eq!(dashboard["students"][0]["loggedIn"], true);

    let status = http_request_json(
        "127.0.0.1",
        "/api/submission-status",
        "POST",
        Some(&json!({"student": student, "examId": exam_id})),
        &[],
        2000,
    )
    .await
    .unwrap();
    assert_eq!(status["submitted"], true);
    assert!(
        login_http("retake-client", &student, "127.0.0.1", false, &exam_id)
            .await
            .unwrap_err()
            .contains("拒绝")
    );

    service.set_client_last_seen(client_id, chrono::Utc::now().timestamp_millis() - 5000);
    let offline = service.dashboard();
    assert_eq!(offline["students"][0]["online"], false);
    assert_eq!(offline["students"][0]["loggedIn"], false);
    assert_eq!(offline["students"][0]["registered"], true);

    heartbeat_http(
        &json!({"clientId": "reconnected-client", "student": student, "examId": exam_id}),
    )
    .await
    .unwrap();
    let reconnected = service.dashboard();
    assert_eq!(reconnected["students"].as_array().unwrap().len(), 1);
    assert_eq!(reconnected["students"][0]["score"], 100);
    assert_eq!(reconnected["students"][0]["loggedIn"], true);

    http_request_json(
        "127.0.0.1",
        "/api/logout",
        "POST",
        Some(&json!({"clientId": "reconnected-client", "examId": exam_id})),
        &[],
        2000,
    )
    .await
    .unwrap();
    let logged_out = service.dashboard();
    assert_eq!(logged_out["students"][0]["online"], true);
    assert_eq!(logged_out["students"][0]["loggedIn"], false);
    assert_eq!(logged_out["students"][0]["submitted"], true);

    let exported = service.export_grades(&results_dir).unwrap();
    assert_eq!(exported["files"].as_array().unwrap().len(), 1);
    assert!(exported.get("classFiles").is_none());
    assert!(!results_dir.join("2401班成绩概览.docx").exists());
    let analysis = std::fs::read(exported["analysisFile"].as_str().unwrap()).unwrap();
    assert_eq!(
        u32::from_le_bytes(analysis[0..4].try_into().unwrap()),
        0x04034b50
    );
    let entries = unzip_stored_entries(&analysis);
    assert_eq!(
        entries.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(),
        vec!["[Content_Types].xml", "_rels/.rels", "word/document.xml"]
    );
    let axml = String::from_utf8(entries[2].1.clone()).unwrap();
    assert!(axml.contains("根据本文档的&quot;考试成绩详情&quot;"));
    assert!(axml.contains("科目名称：Linux操作系统管理"));
    assert!(axml.contains("<w:t xml:space=\"preserve\">张三</w:t>"));
    assert!(axml.contains("<w:t xml:space=\"preserve\">100</w:t>"));
    assert_eq!(axml.matches("<w:tbl>").count(), 1);
    assert!(axml.contains("正确率") && axml.contains("总分"));
    assert!(axml.contains(">100%<"));

    login_http("reconnected-client", &json!({"candidateId": "candidate-test-02", "classId": "2401", "name": "张三", "studentId": "02"}), "127.0.0.1", true, &exam_id).await.unwrap();
    assert_eq!(service.dashboard()["students"].as_array().unwrap().len(), 2);
    assert!(service.has_submitted(&student));

    service.save_state();
    let restored = ExamService::with_state_path(
        results_dir.clone(),
        temp.path().join(".exam-state.json"),
        Some(&sample_paper_path()),
        None,
    );
    assert_eq!(restored.exam_id(), exam_id);
    assert_eq!(restored.dashboard()["students"][0]["score"], 100);
    assert_eq!(restored.dashboard()["students"][0]["loggedIn"], false);
    restored.close();

    let old_exam = service.exam_id();
    service
        .load_paper(&sample_paper_path(), true, None)
        .unwrap();
    assert_ne!(service.exam_id(), old_exam);
    assert_eq!(service.client_count(), 0);
    service.reset_exam().unwrap();
    assert!(service.paper_ready());
    service.delete_paper();
    assert!(!service.paper_ready());
    assert_eq!(service.paper_file_name(), "");
    assert!(service
        .reset_exam()
        .unwrap_err()
        .to_string()
        .contains("尚未导入试卷"));
    assert!(service
        .export_grades(&temp.path().join("无试卷"))
        .unwrap_err()
        .to_string()
        .contains("尚未导入试卷"));
    service.close();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn duplicate_login_delete_force_logout_and_profile_sync() {
    let temp = TempDir::new("mocha-duplicates");
    let sample_path = sample_paper_path();
    let service = ExamService::with_state_path(
        temp.path().join("results"),
        temp.path().join(".exam-state.json"),
        Some(&sample_path),
        None,
    );
    let rejections: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let saved_rejections = rejections.clone();
    service.set_event_handler(Arc::new(move |event| {
        if let ServerEvent::LoginRejected(details) = event {
            saved_rejections.lock().unwrap().push(details);
        }
    }));
    service.start().await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let paper = http_request_json("127.0.0.1", "/api/paper", "GET", None, &[], 2000)
        .await
        .unwrap();
    let exam_id = paper["examId"].as_str().unwrap().to_string();
    let base =
        json!({"candidateId": "candidate-A", "classId": "2401", "name": "张三", "studentId": "01"});

    login_http("client-A", &base, "192.168.1.10", false, &exam_id)
        .await
        .unwrap();
    let err = login_http("client-B", &base, "192.168.1.10", true, &exam_id)
        .await
        .unwrap_err();
    assert!(err.contains("正在考试中"));
    assert_eq!(rejections.lock().unwrap().len(), 1);
    assert_eq!(
        rejections.lock().unwrap()[0]["previous"]["ip"],
        "192.168.1.10"
    );

    service.set_client_progress("client-A", json!({"single": {"answered": 7, "total": 20}}));
    service.set_client_last_seen("client-A", chrono::Utc::now().timestamp_millis() - 5000);
    let resumed = login_http("client-B", &base, "192.168.1.10", true, &exam_id)
        .await
        .unwrap();
    assert_eq!(resumed["resumed"], true);
    assert_eq!(resumed["student"]["candidateId"], "candidate-A");
    let active_dashboard = service.dashboard();
    let active: Vec<&Value> = active_dashboard["students"]
        .as_array()
        .unwrap()
        .iter()
        .collect();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0]["progress"]["single"]["answered"], 7);

    service.set_client_logged_in("client-B", false);
    service.set_client_last_seen("client-B", chrono::Utc::now().timestamp_millis() - 5000);
    assert!(
        login_http("client-C", &base, "192.168.1.20", true, &exam_id)
            .await
            .unwrap_err()
            .contains("IP")
    );
    let ip_rejection = rejections
        .lock()
        .unwrap()
        .iter()
        .find(|r| r["current"]["ip"] == "192.168.1.20")
        .cloned()
        .unwrap();
    assert_eq!(ip_rejection["previous"]["ip"], "192.168.1.10");
    assert!(ip_rejection["previous"]["time"].is_string());
    login_http("client-B", &base, "192.168.1.10", false, &exam_id)
        .await
        .unwrap();

    // Profile update before submission synchronizes via heartbeat acknowledgement.
    let renamed = service
        .update_student_profile("client-B", "name", &json!(" 新名 "))
        .unwrap();
    assert_eq!(renamed.value["student"]["name"], "新名");
    let hb = heartbeat_http(&json!({"clientId": "client-B", "student": base, "studentVersion": 1, "examId": exam_id, "progress": {"single": {"answered": 3, "total": 20}}})).await.unwrap();
    assert_eq!(hb["student"]["name"], "新名");
    assert_eq!(hb["studentVersion"], renamed.student_version);
    let renumber = service
        .update_student_profile("client-B", "studentId", &json!("2"))
        .unwrap();
    heartbeat_http(&json!({"clientId": "client-B", "student": renumber.value["student"], "studentVersion": renumber.student_version, "examId": exam_id})).await.unwrap();
    assert_eq!(
        service.client_profile_ack("client-B"),
        Some(renumber.student_version)
    );

    let current_student = service.client_student("client-B").unwrap();
    let upload = temp.path().join("upload.sqlite3");
    create_submission_database(
        &upload,
        &sample_paper(),
        &exam_id,
        &mocha_core::exam::student_from_json(&current_student),
        &correct_answers(&sample_paper()),
    )
    .unwrap();
    upload_db(&upload, "2401", "client-B", &exam_id, "candidate-A")
        .await
        .unwrap();
    let submitted_rename = service
        .update_student_profile("client-B", "name", &json!("李四"))
        .unwrap();
    assert_eq!(submitted_rename.value["submitted"], true);
    service
        .update_student_profile("client-B", "studentId", &json!("03"))
        .unwrap();
    let final_file = temp
        .path()
        .join("results/2401/2401-李四-03-candidate-A.sqlite3");
    assert!(final_file.exists());
    assert_eq!(read_submission(&final_file).unwrap().student.name, "李四");
    let conn = Connection::open(&final_file).unwrap();
    let score: i64 = conn
        .query_row("SELECT final_score FROM summary", [], |r| r.get(0))
        .unwrap();
    assert_eq!(score, 100);
    drop(conn);
    assert!(service
        .update_student_profile("client-B", "studentId", &json!("abc"))
        .is_err());
    assert!(service
        .update_student_profile("client-B", "name", &json!("   "))
        .is_err());
    let submitted_identity =
        json!({"candidateId": "candidate-A", "classId": "2401", "name": "李四", "studentId": "03"});
    assert!(login_http(
        "client-D",
        &submitted_identity,
        "192.168.1.10",
        true,
        &exam_id
    )
    .await
    .unwrap_err()
    .contains("已提交"));

    service.delete_student("client-B").unwrap();
    assert!(!final_file.exists());
    let forced =
        heartbeat_http(&json!({"clientId": "client-B", "student": base, "examId": exam_id}))
            .await
            .unwrap();
    assert_eq!(forced["forceLogout"], true);
    assert_eq!(forced["student"]["candidateId"], "candidate-A");
    http_request_json(
        "127.0.0.1",
        "/api/logout",
        "POST",
        Some(&json!({"clientId": "client-B", "examId": exam_id})),
        &[],
        2000,
    )
    .await
    .unwrap();
    heartbeat_http(&json!({"clientId": "client-B"}))
        .await
        .unwrap();
    assert!(service.client_student("client-B").is_none());
    login_http("client-B", &base, "192.168.1.10", false, &exam_id)
        .await
        .unwrap();
    assert!(service.dashboard()["students"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["clientId"] == "client-B" && s["progress"]["single"].is_null()));

    // Same studentId with different name is rejected even with confirmDuplicate; name-only conflict still confirms.
    let partial = json!({"candidateId": "partial-candidate", "classId": "2401", "name": "李四", "studentId": "01"});
    assert!(
        login_http("partial-client", &partial, "192.168.1.50", false, &exam_id)
            .await
            .unwrap_err()
            .contains("张三")
    );
    assert!(
        login_http("partial-client", &partial, "192.168.1.50", true, &exam_id)
            .await
            .unwrap_err()
            .contains("张三")
    );
    let name_only = json!({"candidateId": "name-only-candidate", "classId": "2401", "name": "张三", "studentId": "08"});
    assert!(
        login_http("name-only-client", &name_only, "192.168.1.50", false, &exam_id)
            .await
            .unwrap_err()
            .contains("需要确认重复考生信息")
    );
    login_http("name-only-client", &name_only, "192.168.1.50", true, &exam_id)
        .await
        .unwrap();

    // Unregistered client registration then logout.
    heartbeat_http(&json!({"clientId": "unregistered"}))
        .await
        .unwrap();
    assert!(service.dashboard()["students"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["clientId"] == "unregistered"
            && s["online"] == true
            && s["registered"] == false));
    service.close();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn real_client_service_auto_discovers_submits_and_syncs_profile() {
    let temp = TempDir::new("mocha-client-e2e");
    let server = ExamService::with_state_path(
        temp.path().join("server-results"),
        temp.path().join(".exam-state.json"),
        Some(&sample_paper_path()),
        None,
    );
    server.start().await.unwrap();

    let client = ClientService::new(temp.path().join("client-data"));
    let mut events = client.subscribe();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(String, Value)>();
    tokio::spawn(async move {
        while let Ok(event) = events.recv().await {
            let _ = tx.send((event.name.to_string(), event.payload));
        }
    });
    client.start().await;

    tokio::time::timeout(Duration::from_secs(8), async {
        while !client.connection()["connected"].as_bool().unwrap_or(false) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("client discovers server within 8s");
    assert!(client.connection()["host"].is_string());

    let _paper = client.paper().await.unwrap();
    let submitted_status = client
        .submission_status(&json!({"classId": "2401", "name": "自动考生", "studentId": "5"}))
        .await
        .unwrap();
    assert_eq!(submitted_status["submitted"], false);
    let identity = client
        .identity_check(&json!({"classId": "2401", "name": "自动考生", "studentId": "5"}))
        .await
        .unwrap();
    assert_eq!(identity["conflict"], Value::Null);

    let login = client
        .login(&json!({"classId": "2401", "name": " 自动 考生 ", "studentId": "5"}))
        .await
        .unwrap();
    assert_eq!(login["student"]["classId"], "2401");
    assert_eq!(login["student"]["name"], "自动考生");
    assert_eq!(login["student"]["studentId"], "05");
    client.progress(Some(json!({"single": {"answered": 20, "total": 20}})));
    tokio::time::sleep(Duration::from_millis(1200)).await;

    // Find the server client id by dashboard student name.
    let dashboard = server.dashboard();
    let server_client_id = dashboard["students"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "自动考生")
        .unwrap()["clientId"]
        .as_str()
        .unwrap()
        .to_string();
    let update = server
        .update_student_profile(&server_client_id, "name", &json!("新名字"))
        .unwrap();
    assert!(
        server
            .wait_for_profile_sync(&server_client_id, update.student_version, 4000)
            .await
    );
    assert_eq!(client.current_student().unwrap()["name"], "新名字");

    // Answers include the renamed identity in summary only via client student; update paper exam id already stored.
    let result = client
        .submit(&correct_answers(&sample_paper()))
        .await
        .unwrap();
    assert_eq!(result["ok"], true);
    assert!(client.is_submitted());
    tokio::time::sleep(Duration::from_millis(300)).await;
    let dash = server.dashboard();
    let row = dash["students"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["clientId"] == server_client_id)
        .unwrap();
    assert_eq!(row["submitted"], true);
    assert_eq!(row["score"], 100);

    server.delete_student(&server_client_id).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(Some((name, _))) =
                tokio::time::timeout(Duration::from_secs(1), rx.recv()).await
            {
                if name == "client:force-logout" {
                    break;
                }
            }
            if client.current_student().is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("forced logout arrives");
    assert!(client.current_student().is_none());

    client.logout().await;
    assert!(
        !client.connection()["connected"].as_bool().unwrap_or(false)
            || client.current_student().is_none()
    );
    client.close();
    server.close();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn node_electron_modules_interoperate_with_rust_server() {
    let mocha_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .parent()
        .unwrap()
        .join("Mocha");
    let mocha_root = if mocha_root.join("src/server/service.js").is_file() {
        mocha_root
    } else {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .unwrap()
            .join("Mocha")
    };
    if !mocha_root.join("src/server/service.js").is_file() {
        eprintln!("跳过：未找到原 Electron 工程 {}", mocha_root.display());
        return;
    }
    let temp = TempDir::new("mocha-cross-node");
    let service = ExamService::with_state_path(
        temp.path().join("results"),
        temp.path().join(".exam-state.json"),
        Some(&sample_paper_path()),
        None,
    );
    service.start().await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let student = json!({"candidateId": "node-candidate", "classId": "2401", "name": "跨端考生", "studentId": "08"});
    let exam_id = service.exam_id();
    let client_id = "node-electron-client";
    login_http(client_id, &student, "127.0.0.1", false, &exam_id)
        .await
        .unwrap();

    let script = r#"
const fs = require('node:fs');
const path = require('node:path');
const { parsePaper, publicPaper, allQuestions } = require(path.join(process.argv[1], 'src/shared/paper-parser.js'));
const { createSubmissionDatabase, gradeSubmission } = require(path.join(process.argv[1], 'src/shared/exam.js'));
const { httpRequest } = require(path.join(process.argv[1], 'src/shared/lan.js'));
(async () => {
  const examId = process.argv[2];
  const paper = parsePaper(fs.readFileSync(process.argv[3], 'utf8'));
  const pub = publicPaper(paper);
  const student = { candidateId: 'node-candidate', classId: '2401', name: '跨端考生', studentId: '08', ip: '127.0.0.1' };
  const answers = {};
  for (const q of allQuestions(paper)) {
    if (q.type === 'multiple') answers[q.id] = q.answer.split('');
    else if (q.type === 'blank') answers[q.id] = q.blankAnswers.map(s => s.split('|')[0].replace(/[<>\[\]]/g, '').trim());
    else if (q.type === 'essay') answers[q.id] = [q.keywords.map(g => g.split('|')[0].replace(/[<>\[\]]/g, '').trim()).join(' ')];
    else answers[q.id] = q.answer;
  }
  const file = process.argv[4];
  createSubmissionDatabase(file, { ...pub, examId }, student, answers);
  const body = fs.readFileSync(file);
  const result = await httpRequest('127.0.0.1', '/api/results/2401', {
    method: 'PUT', timeout: 10000,
    headers: { 'Content-Type': 'application/octet-stream', 'X-Exam-Client': 'node-electron-client', 'X-Exam-Id': examId, 'X-Candidate-Id': 'node-candidate' },
    body,
  });
  process.stdout.write(JSON.stringify(result));
})().catch(e => { console.error(e); process.exit(1); });
"#;
    let node_paper = node_paper_copy(temp.path());
    let upload_file = temp.path().join("node-created.sqlite3");
    let out = std::process::Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&mocha_root)
        .arg(&exam_id)
        .arg(&node_paper)
        .arg(&upload_file)
        .output()
        .expect("run node interop script");
    assert!(
        out.status.success(),
        "node stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["finalScore"], 100);

    let stored = temp
        .path()
        .join("results/2401/2401-跨端考生-08-node-candidate.sqlite3");
    let verify_script = r#"
const { readSubmission, gradeSubmission } = require(process.argv[1] + '/src/shared/exam.js');
const { parsePaper } = require(process.argv[1] + '/src/shared/paper-parser.js');
const fs = require('node:fs');
const s = readSubmission(process.argv[2]);
const p = parsePaper(fs.readFileSync(process.argv[3], 'utf8'));
const g = gradeSubmission(p, s.answers);
if (s.student.name !== '跨端考生' || s.student.ip !== '127.0.0.1' || g.finalScore !== 100) process.exit(2);
console.log('ok');
"#;
    let verify = std::process::Command::new("node")
        .arg("-e")
        .arg(verify_script)
        .arg(&mocha_root)
        .arg(&stored)
        .arg(&node_paper)
        .output()
        .unwrap();
    assert!(
        verify.status.success(),
        "node verify stderr: {}",
        String::from_utf8_lossy(&verify.stderr)
    );
    service.close();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rust_client_interoperates_with_original_node_server() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;

    tokio::time::sleep(Duration::from_millis(400)).await;
    let temp = TempDir::new("mocha-rust-client-node-server");
    let mocha_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .unwrap()
        .join("Mocha");
    if !mocha_root.join("src/server/service.js").is_file() {
        eprintln!("跳过：未找到原 Electron 工程 {}", mocha_root.display());
        return;
    }

    let script = r#"
const path = require('node:path');
const { ExamService } = require(path.join(process.argv[1], 'src/server/service.js'));
(async () => {
  const service = new ExamService({ resultsDir: process.argv[2], initialPaperPath: process.argv[3] });
  await service.start();
  console.log('READY ' + service.examId);
  const shutdown = () => { service.close(); process.exit(0); };
  process.on('SIGTERM', shutdown);
  process.on('SIGINT', shutdown);
})().catch(e => { console.error(e); process.exit(1); });
"#;
    let node_paper = node_paper_copy(temp.path());
    let mut child = std::process::Command::new("node")
        .arg("-e")
        .arg(script)
        .arg(&mocha_root)
        .arg(temp.path().join("results"))
        .arg(&node_paper)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn original Node ExamService");
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) if line.starts_with("READY ") => {
                    let _ = tx.send(line.trim()[6..].to_string());
                    break;
                }
                Ok(_) => {}
            }
        }
    });
    let node_exam_id = tokio::task::spawn_blocking(move || {
        rx.recv_timeout(Duration::from_secs(15))
            .expect("Node 服务端未就绪")
    })
    .await
    .unwrap();
    assert!(!node_exam_id.is_empty());

    let client = ClientService::new(temp.path().join("client-data"));
    client.start().await;
    tokio::time::timeout(Duration::from_secs(8), async {
        while !client.connection()["connected"].as_bool().unwrap_or(false) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("Rust 客户端连接原 Node 服务端超时");

    client.paper().await.unwrap();
    let login = client
        .login(&json!({"classId": "2401", "name": "新旧互通", "studentId": "9"}))
        .await
        .unwrap();
    assert_eq!(login["student"]["studentId"], "09");
    let submit = client
        .submit(&correct_answers(&sample_paper()))
        .await
        .unwrap();
    assert_eq!(submit["ok"], true);

    let dashboard = http_request_json("127.0.0.1", "/api/dashboard", "GET", None, &[], 2000)
        .await
        .unwrap();
    assert_eq!(dashboard["examId"], node_exam_id);
    let row = dashboard["students"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "新旧互通")
        .unwrap();
    assert_eq!(row["submitted"], true);
    assert_eq!(row["score"], 100);

    client.close();
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn export_grades_only_creates_quality_analysis_docx() {
    let temp = TempDir::new("mocha-export-only-analysis");
    let results_dir = temp.path().join("results");
    assert!(!results_dir.exists());
    let service = ExamService::with_state_path(
        results_dir.clone(),
        temp.path().join(".exam-state.json"),
        None,
        None,
    );
    service
        .load_paper(&sample_paper_path(), true, Some("测试试卷.md"))
        .unwrap();
    let out_dir = temp.path().join("export-out");
    let exported = service.export_grades(&out_dir).unwrap();
    assert_eq!(exported["files"].as_array().unwrap().len(), 1);
    assert!(exported.get("classFiles").is_none());
    let analysis_path = out_dir.join("质量分析提示词与参考数据.docx");
    assert_eq!(
        exported["analysisFile"].as_str().unwrap(),
        analysis_path.to_string_lossy()
    );
    assert!(analysis_path.is_file());
    let entries = std::fs::read_dir(&out_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert_eq!(entries, vec!["质量分析提示词与参考数据.docx"]);
    service.close();
}

#[test]
fn quality_analysis_docx_groups_by_class_with_per_type_ratio_and_rate() {
    use mocha_core::docx::{create_quality_analysis_docx, ExportStudent, ExportType};

    let type_row = |c1, t1, c2, t2| {
        vec![
            ExportType {
                label: "单选题".into(),
                total: t1,
                correct: c1,
                incorrect: t1 - c1,
                earned: c1 as f64,
                maximum: t1 as f64,
            },
            ExportType {
                label: "判断题".into(),
                total: t2,
                correct: c2,
                incorrect: t2 - c2,
                earned: c2 as f64,
                maximum: t2 as f64,
            },
        ]
    };
    let students = vec![
        ExportStudent {
            class_id: "2401".into(),
            name: "张三".into(),
            student_id: "01".into(),
            submitted: true,
            score: Some(80),
            total_score: 100.0,
            types: type_row(7, 10, 4, 6),
        },
        ExportStudent {
            class_id: "2401".into(),
            name: "李四".into(),
            student_id: "02".into(),
            submitted: true,
            score: Some(50),
            total_score: 100.0,
            types: type_row(5, 10, 3, 6),
        },
        ExportStudent {
            class_id: "2402".into(),
            name: "王五".into(),
            student_id: "01".into(),
            submitted: false,
            score: None,
            total_score: 100.0,
            types: type_row(0, 10, 0, 6),
        },
    ];
    let bytes = create_quality_analysis_docx("测试科目", &students);
    let entries = unzip_stored_entries(&bytes);
    let xml = String::from_utf8(entries[2].1.clone()).unwrap();

    assert_eq!(xml.matches("<w:tbl>").count(), 2);
    assert!(xml.contains(">班级：2401</w:t>") && xml.contains(">班级：2402</w:t>"));
    assert!(xml.contains(">学号</w:t>") && xml.contains(">姓名</w:t>"));
    assert!(xml.contains(">单选题正确数/题量</w:t>") && xml.contains(">判断题正确数/题量</w:t>"));
    assert!(xml.contains(">正确率</w:t>") && xml.contains(">总分</w:t>"));
    assert!(xml.contains(">7/10</w:t>") && xml.contains(">4/6</w:t>"));
    assert!(xml.contains(">68.8%</w:t>"));
    assert!(xml.contains(">80</w:t>"));
    assert!(xml.contains(">未提交</w:t>"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn server_falls_back_to_next_port_and_client_uses_discovered_port() {
    let temp = TempDir::new("mocha-port-fallback");
    let blocker = tokio::net::TcpListener::bind(("0.0.0.0", mocha_core::lan::HTTP_PORT))
        .await
        .expect("预占默认 HTTP 端口 41731 失败（请确保测试前 41731 空闲）");
    let service = ExamService::with_state_path(
        temp.path().join("results"),
        temp.path().join(".exam-state.json"),
        Some(&sample_paper_path()),
        None,
    );
    service.start().await.unwrap();
    let port = service.http_port();
    assert!(port > mocha_core::lan::HTTP_PORT);
    assert_eq!(service.dashboard()["httpPort"], json!(port));
    let health = mocha_core::lan::http_request_json_on(
        "127.0.0.1",
        port,
        "/api/health",
        "GET",
        None,
        &[],
        2000,
    )
    .await
    .unwrap();
    assert_eq!(health["examId"], service.dashboard()["examId"]);

    let client = ClientService::new(temp.path().join("client-data"));
    client.start().await;
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if client.connection()["connected"].as_bool().unwrap_or(false) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("客户端未通过 UDP 发现连接到非默认端口服务端");
    assert_eq!(client.connection()["httpPort"], json!(port));

    let paper = client.paper().await.unwrap();
    assert_eq!(paper["examId"], service.dashboard()["examId"]);
    let login = client
        .login(&json!({"classId": "2401", "name": "备用端口考生", "studentId": "03"}))
        .await
        .unwrap();
    assert!(login["student"]["studentId"].is_string());
    let submit = client
        .submit(&correct_answers(&sample_paper()))
        .await
        .unwrap();
    assert_eq!(submit["ok"], true);
    let dashboard = service.dashboard();
    let row = dashboard["students"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "备用端口考生")
        .unwrap();
    assert_eq!(row["submitted"], true);
    assert_eq!(row["score"], 100);

    client.close();
    service.close();
    drop(blocker);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn student_id_name_mismatch_rejected_and_profile_conflict_checked() {
    let temp = TempDir::new("mocha-id-name-mismatch");
    let service = ExamService::with_state_path(
        temp.path().join("results"),
        temp.path().join(".exam-state.json"),
        Some(&sample_paper_path()),
        None,
    );
    let rejections = Arc::new(Mutex::new(Vec::<Value>::new()));
    let saved = rejections.clone();
    service.set_event_handler(Arc::new(move |event| {
        if let ServerEvent::LoginRejected(details) = event {
            saved.lock().unwrap().push(details);
        }
    }));
    service.start().await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let exam_id = service.exam_id();

    let a = json!({"candidateId": "cid-a", "classId": "2401", "name": "张三", "studentId": "05"});
    login_http("client-A", &a, "192.168.1.21", false, &exam_id)
        .await
        .unwrap();
    let a_client_id = service.dashboard()["students"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["candidateId"] == "cid-a")
        .unwrap()["clientId"]
        .as_str()
        .unwrap()
        .to_string();

    let b = json!({"candidateId": "cid-b", "classId": "2401", "name": "李四", "studentId": "05"});
    let check: Value = http_request_json(
        "127.0.0.1",
        "/api/identity-check",
        "POST",
        Some(&json!({"examId": exam_id, "student": b})),
        &[],
        2000,
    )
    .await
    .unwrap();
    assert_eq!(check["conflict"], Value::Null);
    assert_eq!(check["mismatch"]["name"], "张三");
    let self_check: Value = http_request_json(
        "127.0.0.1",
        "/api/identity-check",
        "POST",
        Some(&json!({"examId": exam_id, "student": {"classId": "2401", "name": "张三", "studentId": "05"}})),
        &[],
        2000,
    )
    .await
    .unwrap();
    assert!(
        self_check["rejection"].as_str().unwrap_or("").contains("正在考试中"),
        "{self_check}"
    );

    let active_err = login_http("client-B", &b, "192.168.1.22", true, &exam_id)
        .await
        .unwrap_err();
    assert!(active_err.contains("张三") && active_err.contains("正在考试"), "{active_err}");

    service.set_client_logged_in(&a_client_id, false);
    service.set_client_last_seen(&a_client_id, chrono::Utc::now().timestamp_millis() - 60_000);
    let offline_err = login_http("client-B", &b, "192.168.1.22", true, &exam_id)
        .await
        .unwrap_err();
    assert!(
        offline_err.contains("张三") && offline_err.contains("当前未在考试"),
        "{offline_err}"
    );
    assert_eq!(rejections.lock().unwrap().len(), 2);
    assert!(rejections.lock().unwrap().iter().all(|d| d["kind"] == "login-rejected"
        && !d["reason"].as_str().unwrap_or("").is_empty()
        && d["previous"].is_object()
        && d["current"].is_object()));
    assert!(service
        .dashboard()["students"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["candidateId"] != "cid-b"));

    // Student A submits with original name, then mismatch is reported as 已提交试卷 (not self submitted).
    let a_paper = sample_paper();
    let sub_file = temp.path().join("a-submit.sqlite3");
    create_submission_database(
        &sub_file,
        &a_paper,
        &exam_id,
        &Student {
            candidate_id: "cid-a".into(),
            class_id: "2401".into(),
            name: "张三".into(),
            student_id: "05".into(),
            ip: None,
        },
        &correct_answers(&a_paper),
    )
    .unwrap();
    upload_db(&sub_file, "2401", &a_client_id, &exam_id, "cid-a")
        .await
        .unwrap();
    assert_eq!(
        service.dashboard()["students"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["candidateId"] == "cid-a")
            .unwrap()["submitted"],
        true
    );

    let raw_mismatch = http_request_raw(
        "127.0.0.1",
        "/api/login",
        "POST",
        &[("Content-Type".into(), "application/json".into())],
        Some(
            serde_json::to_vec(&json!({
                "clientId": "client-B2", "lanIp": "192.168.1.22", "examId": exam_id,
                "confirmDuplicate": true, "student": b,
            }))
            .unwrap(),
        ),
        3000,
    )
    .await
    .unwrap_err();
    assert!(raw_mismatch.contains("已提交试卷") && raw_mismatch.contains("张三"), "{raw_mismatch}");

    // update_student_profile rejects studentId collision with another candidate.
    let c = json!({"candidateId": "cid-c", "classId": "2401", "name": "王五", "studentId": "06"});
    login_http("client-C", &c, "192.168.1.23", false, &exam_id)
        .await
        .unwrap();
    let c_client_id = service.dashboard()["students"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["candidateId"] == "cid-c")
        .unwrap()["clientId"]
        .as_str()
        .unwrap()
        .to_string();
    let conflict_err = service
        .update_student_profile(&c_client_id, "studentId", &json!("5"))
        .err()
        .expect("学号冲突修改应被拒绝")
        .to_string();
    assert!(conflict_err.contains("05") || conflict_err.contains("张三"), "{conflict_err}");
    assert_eq!(
        service
            .dashboard()["students"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["candidateId"] == "cid-c")
            .unwrap()["studentId"],
        "06"
    );

    service.close();
}

#[tokio::test]
async fn crash_recovery_restores_submitted_results_and_state_saver_never_starves() {
    let temp = TempDir::new("mocha-crash-recovery");
    let results_dir = temp.path().join("results");
    let state_path = temp.path().join(".exam-state.json");
    let service = ExamService::with_state_path(
        results_dir.clone(),
        state_path.clone(),
        Some(&sample_paper_path()),
        None,
    );
    service.start().await.unwrap();

    let exam_id = service.exam_id();
    let student = json!({"candidateId": "candidate-rec-01", "classId": "2401", "name": "恢复甲", "studentId": "01"});
    login_http("client-rec-1", &student, "127.0.0.1", false, &exam_id)
        .await
        .unwrap();

    for _ in 0..14 {
        heartbeat_http(&json!({
            "clientId": "client-rec-1",
            "lanIp": "127.0.0.1",
            "student": student,
            "examId": exam_id,
        }))
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
    }
    let saved_json: Value = serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert!(
        saved_json["clients"].as_array().map(|arr| !arr.is_empty()).unwrap_or(false),
        "状态保存线程在高频心跳下被饿死，未及时写入考生记录"
    );

    let private = sample_paper();
    let file = temp.path().join("sub-rec.sqlite3");
    create_submission_database(
        &file,
        &private,
        &exam_id,
        &mocha_core::exam::student_from_json(&student),
        &correct_answers(&private),
    )
    .unwrap();
    let upload = upload_db(&file, "2401", "client-rec-1", &exam_id, "candidate-rec-01")
        .await
        .unwrap();
    assert_eq!(upload["finalScore"], 100);

    let hb = heartbeat_http(&json!({
        "clientId": "client-rec-1",
        "lanIp": "127.0.0.1",
        "student": student,
        "examId": exam_id,
        "submitted": false,
    }))
    .await
    .unwrap();
    assert_eq!(hb["submitted"], true);
    assert_eq!(service.dashboard()["students"][0]["submitted"], true);

    service.close();
    tokio::time::sleep(Duration::from_millis(400)).await;

    let stale = json!({
        "version": 1,
        "examId": exam_id,
        "paperFileName": "测试试卷.md",
        "clients": [],
    });
    std::fs::write(&state_path, serde_json::to_string(&stale).unwrap()).unwrap();

    let other_exam_file = results_dir.join("2401").join("2401-别人-02-other-cid.sqlite3");
    let other_student = json!({"candidateId": "other-cid", "classId": "2401", "name": "别人", "studentId": "02"});
    create_submission_database(
        &other_exam_file,
        &private,
        "some-other-exam-id",
        &mocha_core::exam::student_from_json(&other_student),
        &correct_answers(&private),
    )
    .unwrap();

    let restored = ExamService::with_state_path(results_dir.clone(), state_path.clone(), None, None);
    restored.restore_paper(&sample_paper_path()).unwrap();
    assert!(restored.has_submitted(&student));
    let dash = restored.dashboard();
    let list = dash["students"].as_array().unwrap();
    assert_eq!(list.len(), 1, "跨批次或其他考生的成绩文件不应混入恢复结果");
    assert_eq!(list[0]["submitted"], true);
    assert_eq!(list[0]["score"], 100);
    assert_eq!(list[0]["candidateId"], "candidate-rec-01");

    restored.load_paper(&sample_paper_path(), true, None).unwrap();
    assert_eq!(restored.client_count(), 0);
    assert!(!restored.has_submitted(&student));
}
