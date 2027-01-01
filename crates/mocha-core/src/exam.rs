use crate::paper::{all_questions, Paper, Question};
use anyhow::{anyhow, Context, Result};
use chrono::Utc;
use regex::{escape, Regex, RegexBuilder};
use rusqlite::{params, Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::Path;
use std::sync::LazyLock;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Student {
    #[serde(default)]
    pub candidate_id: String,
    pub class_id: String,
    pub name: String,
    pub student_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ip: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GradeDetail {
    pub question_id: String,
    pub earned: f64,
    pub maximum: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GradingResult {
    pub details: Vec<GradeDetail>,
    pub raw_score: f64,
    pub final_score: i64,
    pub total_score: f64,
}

pub fn student_from_json(value: &Value) -> Student {
    let text = |key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let ip = value
        .get("ip")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Student {
        candidate_id: text("candidateId"),
        class_id: text("classId"),
        name: text("name"),
        student_id: text("studentId"),
        ip,
    }
}

#[derive(Debug, Clone)]
pub struct Submission {
    pub student: Student,
    pub exam_id: String,
    pub answers: Map<String, Value>,
}

pub fn js_number_string(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        let mut s = format!("{}", value);
        while s.contains('.') && s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
        s
    }
}

static SPACE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
static OPTIONAL_TOKEN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[[^\[\]]*\]").unwrap());

fn value_to_js_string(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n
            .as_f64()
            .map(js_number_string)
            .unwrap_or_else(|| n.to_string()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| value_to_js_string(Some(v)))
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_string(),
    }
}

pub fn normalized(value: Option<&Value>) -> String {
    let text = value_to_js_string(value).replace('\u{feff}', "");
    SPACE_RE.replace_all(&text, "").to_lowercase()
}

fn values(answer: Option<&Value>) -> Vec<Option<&Value>> {
    match answer {
        Some(Value::Array(items)) => items.iter().map(Some).collect(),
        other => vec![other],
    }
}

fn optional_pattern(source: &str) -> String {
    let mut pattern = String::new();
    let mut last = 0;
    for token in OPTIONAL_TOKEN_RE.find_iter(source) {
        pattern.push_str(&escape(&normalized(Some(&Value::String(
            source[last..token.start()].to_string(),
        )))));
        let raw = token.as_str();
        let body = normalized(Some(&Value::String(raw[1..raw.len() - 1].to_string())));
        pattern.push_str(&format!("(?:{})?", escape(&body)));
        last = token.end();
    }
    pattern.push_str(&escape(&normalized(Some(&Value::String(
        source[last..].to_string(),
    )))));
    pattern
}

fn blank_alternative_matches(expected: &str, actual: Option<&Value>) -> bool {
    RegexBuilder::new(&format!("^{}$", optional_pattern(expected)))
        .case_insensitive(true)
        .build()
        .map(|re| re.is_match(&normalized(actual)))
        .unwrap_or(false)
}

fn keyword_group_matches(group: &str, combined: &str) -> bool {
    group
        .split('|')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .any(|alternative| {
            RegexBuilder::new(&optional_pattern(alternative))
                .case_insensitive(true)
                .build()
                .map(|re| re.is_match(combined))
                .unwrap_or(false)
        })
}

pub fn grade_question(question: &Question, answer: Option<&Value>) -> f64 {
    let earned = match question.question_type.as_str() {
        "single" => {
            if normalized(answer)
                == normalized(
                    question
                        .answer
                        .as_ref()
                        .map(|s| Value::String(s.clone()))
                        .as_ref(),
                )
            {
                question.score
            } else {
                0.0
            }
        }
        "multiple" => {
            let mut selected: Vec<String> = values(answer).into_iter().map(normalized).collect();
            selected.sort();
            let expected_clean: String = question
                .answer
                .clone()
                .unwrap_or_default()
                .chars()
                .filter(|c| !matches!(c, '|' | '、' | '，' | ',') && !c.is_whitespace())
                .collect();
            let mut expected: Vec<String> = expected_clean
                .chars()
                .map(|c| normalized(Some(&Value::String(c.to_string()))))
                .collect();
            expected.sort();
            if selected.concat() == expected.concat() {
                question.score
            } else {
                0.0
            }
        }
        "judge" => {
            let raw = question.answer.as_deref().unwrap_or("");
            let expected = match raw {
                "true" | "正确" | "对" | "√" => "对",
                "false" | "错误" | "错" | "×" => "错",
                other => other,
            };
            if matches!(answer, Some(Value::String(s)) if s == expected) {
                question.score
            } else {
                0.0
            }
        }
        "blank" => {
            let lines: Vec<&str> = if !question.blank_answers.is_empty() {
                question.blank_answers.iter().map(String::as_str).collect()
            } else {
                question.answer.as_deref().unwrap_or("").lines().collect()
            };
            let expected: Vec<&str> = lines.into_iter().map(str::trim).collect();
            let actual = values(answer);
            let correct = expected
                .iter()
                .enumerate()
                .filter(|(index, item)| {
                    item.split('|')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .any(|alt| {
                            blank_alternative_matches(alt, actual.get(*index).copied().flatten())
                        })
                })
                .count();
            if !expected.is_empty() {
                question.score * correct as f64 / expected.len() as f64
            } else {
                0.0
            }
        }
        "essay" => {
            let actual = values(answer);
            if !question.keywords.is_empty() {
                let combined = normalized(Some(&Value::String(
                    actual
                        .iter()
                        .map(|v| value_to_js_string(*v))
                        .collect::<Vec<_>>()
                        .join(" "),
                )));
                let correct = question
                    .keywords
                    .iter()
                    .filter(|kw| keyword_group_matches(kw, &combined))
                    .count();
                question.score * correct as f64 / question.keywords.len() as f64
            } else {
                let expected: Vec<&str> = question
                    .answer
                    .as_deref()
                    .unwrap_or("")
                    .split('|')
                    .collect();
                let correct = expected
                    .iter()
                    .enumerate()
                    .filter(|(index, item)| {
                        normalized(Some(&Value::String(item.to_string())))
                            == normalized(actual.get(*index).copied().flatten())
                    })
                    .count();
                if !expected.is_empty() {
                    question.score * correct as f64 / expected.len() as f64
                } else {
                    0.0
                }
            }
        }
        _ => 0.0,
    };
    let rounded = (earned * 100.0).round() / 100.0;
    if rounded == 0.0 {
        0.0
    } else {
        rounded
    }
}

pub fn grade_submission(paper: &Paper, answers: &Map<String, Value>) -> GradingResult {
    let details: Vec<GradeDetail> = all_questions(paper)
        .into_iter()
        .map(|question| GradeDetail {
            question_id: question.id.clone(),
            earned: grade_question(question, answers.get(&question.id)),
            maximum: question.score,
        })
        .collect();
    let raw_score = details.iter().map(|d| d.earned).sum::<f64>();
    GradingResult {
        details,
        raw_score,
        final_score: (raw_score + 0.5).floor() as i64,
        total_score: paper.total_score,
    }
}

pub fn now_iso() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

pub fn create_submission_database(
    file_path: &Path,
    paper: &Paper,
    exam_id: &str,
    student: &Student,
    answers: &Map<String, Value>,
) -> Result<()> {
    if let Some(parent) = file_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let _ = std::fs::remove_file(file_path);
    let mut conn = Connection::open(file_path)?;
    conn.execute_batch("PRAGMA journal_mode = DELETE; PRAGMA foreign_keys = ON;")?;
    let tx = conn.transaction()?;
    tx.execute_batch(
        r#"
      CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL);
      CREATE TABLE answers (
        question_id TEXT PRIMARY KEY,
        question_type TEXT NOT NULL,
        question_number INTEGER NOT NULL,
        question_text TEXT NOT NULL,
        answer_json TEXT NOT NULL,
        earned_score REAL,
        maximum_score REAL NOT NULL
      );
      CREATE TABLE summary (
        candidate_id TEXT PRIMARY KEY,
        exam_id TEXT NOT NULL,
        class_id TEXT NOT NULL,
        student_name TEXT NOT NULL,
        student_id TEXT NOT NULL,
        ip_address TEXT NOT NULL DEFAULT '',
        submitted_at TEXT NOT NULL,
        raw_score REAL,
        final_score INTEGER,
        total_score REAL NOT NULL
      );
    "#,
    )?;
    let submitted_at = now_iso();
    let ip_address = student.ip.as_deref().unwrap_or("");
    let metadata = [
        ("format_version", "2".to_string()),
        ("candidate_id", student.candidate_id.clone()),
        ("exam_id", exam_id.to_string()),
        ("class_id", student.class_id.clone()),
        ("student_name", student.name.clone()),
        ("student_id", student.student_id.clone()),
        ("ip_address", ip_address.to_string()),
        ("submitted_at", submitted_at.clone()),
        ("total_score", js_number_string(paper.total_score)),
    ];
    for (key, value) in metadata {
        tx.execute(
            "INSERT INTO metadata (key, value) VALUES (?1, ?2)",
            params![key, value],
        )?;
    }
    for question in all_questions(paper) {
        let answer_json = serde_json::to_string(answers.get(&question.id).unwrap_or(&Value::Null))?;
        tx.execute(
            "INSERT INTO answers (question_id, question_type, question_number, question_text, answer_json, maximum_score) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![question.id, question.question_type, question.number as i64, question.text, answer_json, question.score],
        )?;
    }
    tx.execute(
        "INSERT INTO summary (candidate_id, exam_id, class_id, student_name, student_id, ip_address, submitted_at, total_score) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![student.candidate_id, exam_id, student.class_id, student.name, student.student_id, ip_address, submitted_at, paper.total_score],
    )?;
    tx.commit()?;
    Ok(())
}

pub fn read_submission(file_path: &Path) -> Result<Submission> {
    let conn = Connection::open_with_flags(file_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let has_ip_column = {
        let mut stmt = conn.prepare("PRAGMA table_info(summary)")?;
        let names: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        names.iter().any(|name| name == "ip_address")
    };
    let query = format!(
        "SELECT candidate_id, exam_id, class_id, student_name, student_id, {} FROM summary LIMIT 1",
        if has_ip_column { "ip_address" } else { "''" }
    );
    let mut stmt = conn.prepare(&query)?;
    let mut rows = stmt.query([])?;
    let Some(row) = rows.next()? else {
        return Err(anyhow!("提交文件缺少学生信息"));
    };
    let mut student = Student {
        candidate_id: row.get(0)?,
        class_id: row.get(2)?,
        name: row.get(3)?,
        student_id: row.get(4)?,
        ip: None,
    };
    let exam_id: String = row.get(1)?;
    let ip: String = row.get(5)?;
    if !ip.is_empty() {
        student.ip = Some(ip);
    }
    let mut answer_stmt = conn.prepare("SELECT question_id, answer_json FROM answers")?;
    let answer_rows = answer_stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut answers = Map::new();
    for entry in answer_rows {
        let (id, json) = entry?;
        answers.insert(id, serde_json::from_str(&json).unwrap_or(Value::Null));
    }
    Ok(Submission {
        student,
        exam_id,
        answers,
    })
}

pub fn update_submission_student(file_path: &Path, student: &Student) -> Result<()> {
    let mut conn = Connection::open(file_path)?;
    let tx = conn.transaction()?;
    let changed = tx.execute(
        "UPDATE summary SET student_name = ?1, student_id = ?2",
        params![student.name, student.student_id],
    )?;
    if changed == 0 {
        return Err(anyhow!("提交文件缺少学生信息"));
    }
    tx.execute(
        "UPDATE metadata SET value = ?1 WHERE key = 'student_name'",
        params![student.name],
    )?;
    tx.execute(
        "UPDATE metadata SET value = ?1 WHERE key = 'student_id'",
        params![student.student_id],
    )?;
    tx.commit().context("提交文件更新事务失败")?;
    Ok(())
}

pub fn save_grades(file_path: &Path, result: &GradingResult) -> Result<()> {
    let mut conn = Connection::open(file_path)?;
    let tx = conn.transaction()?;
    for detail in &result.details {
        tx.execute(
            "UPDATE answers SET earned_score = ?1 WHERE question_id = ?2",
            params![detail.earned, detail.question_id],
        )?;
    }
    tx.execute(
        "UPDATE summary SET raw_score = ?1, final_score = ?2",
        params![result.raw_score, result.final_score],
    )?;
    tx.commit()?;
    Ok(())
}
