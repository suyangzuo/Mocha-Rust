use futures_util::future::join_all;
use mocha_core::exam::create_submission_database;
use mocha_core::lan::{http_request_json, http_request_raw};
use mocha_core::paper::{all_questions, parse_paper, public_paper, Paper, Question};
use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::time::Duration;
use uuid::Uuid;

struct SimStudent {
    class_id: String,
    name: String,
    student_id: String,
    client_id: String,
    candidate_id: String,
    should_submit: bool,
    submitted: bool,
    index: usize,
}

fn random_value(index: usize, question_index: usize, salt: u32) -> u32 {
    let mut value = ((index + 1) as u32).wrapping_mul(374_761_393)
        ^ ((question_index + 1) as u32).wrapping_mul(668_265_263)
        ^ salt.wrapping_mul(2_246_822_519);
    value = (value ^ (value >> 13)).wrapping_mul(1_274_126_177);
    value ^ (value >> 16)
}

fn answers_for(student: &SimStudent, questions: &[&Question]) -> Map<String, Value> {
    let mut answers = Map::new();
    for (question_index, question) in questions.iter().enumerate() {
        let correct = random_value(student.index, question_index, 90) % 2 == 0;
        let answer = match question.question_type.as_str() {
            "single" => {
                let right = question.answer.as_deref().unwrap_or("");
                let chosen = if correct {
                    right.to_string()
                } else {
                    question
                        .options
                        .iter()
                        .find(|o| o.key != right)
                        .map(|o| o.key.clone())
                        .unwrap_or_else(|| "A".into())
                };
                Value::String(chosen)
            }
            "judge" => {
                let right = question.answer.as_deref().unwrap_or("");
                let wrong = if right == "对" { "错" } else { "对" };
                Value::String(if correct { right } else { wrong }.to_string())
            }
            "multiple" => {
                if correct {
                    Value::Array(
                        question
                            .answer
                            .as_deref()
                            .unwrap_or("")
                            .chars()
                            .map(|c| Value::String(c.to_string()))
                            .collect(),
                    )
                } else {
                    let all: Vec<char> = question
                        .options
                        .iter()
                        .filter_map(|o| o.key.chars().next())
                        .collect();
                    let answer = question.answer.as_deref().unwrap_or("");
                    let mut wrong: Vec<char> = all
                        .iter()
                        .copied()
                        .enumerate()
                        .filter(|(i, _)| *i != question_index % all.len())
                        .map(|(_, c)| c)
                        .collect();
                    let sorted_wrong: String = {
                        let mut v = wrong.clone();
                        v.sort();
                        v.into_iter().collect()
                    };
                    let mut sorted_answer: Vec<char> = answer.chars().collect();
                    sorted_answer.sort();
                    if sorted_wrong == sorted_answer.iter().collect::<String>() {
                        wrong = all
                            .iter()
                            .copied()
                            .enumerate()
                            .filter(|(i, _)| *i != (question_index + 1) % all.len())
                            .map(|(_, c)| c)
                            .collect();
                    }
                    Value::Array(
                        wrong
                            .into_iter()
                            .map(|c| Value::String(c.to_string()))
                            .collect(),
                    )
                }
            }
            "blank" => {
                let blanks: Vec<&str> = if !question.blank_answers.is_empty() {
                    question.blank_answers.iter().map(String::as_str).collect()
                } else {
                    question.answer.as_deref().unwrap_or("").lines().collect()
                };
                Value::Array(
                    blanks
                        .into_iter()
                        .enumerate()
                        .map(|(blank_index, answer)| {
                            if random_value(student.index, question_index, blank_index as u32 + 1)
                                % 2
                                == 0
                            {
                                Value::String(
                                    answer
                                        .split('|')
                                        .next()
                                        .unwrap_or("")
                                        .replace(['[', ']'], "")
                                        .trim()
                                        .to_string(),
                                )
                            } else {
                                Value::String(format!("错误答案{}", blank_index + 1))
                            }
                        })
                        .collect(),
                )
            }
            _ => Value::Array(
                (0..question.blank_count)
                    .map(|blank_index| {
                        if random_value(student.index, question_index, blank_index as u32 + 1) % 2
                            == 0
                        {
                            Value::String(
                                question
                                    .keywords
                                    .iter()
                                    .map(|g| {
                                        g.split('|')
                                            .next()
                                            .unwrap_or("")
                                            .replace(['[', ']'], "")
                                            .trim()
                                            .to_string()
                                    })
                                    .collect::<Vec<_>>()
                                    .join(" "),
                            )
                        } else {
                            Value::String("未包含作答要点".into())
                        }
                    })
                    .collect(),
            ),
        };
        answers.insert(question.id.clone(), answer);
    }
    answers
}

async fn post_heartbeat(student: &SimStudent, exam_id: &str, progress: &Value) {
    let _ = http_request_json("127.0.0.1", "/api/heartbeat", "POST", Some(&json!({
        "clientId": student.client_id,
        "student": {"candidateId": student.candidate_id, "classId": student.class_id, "name": student.name, "studentId": student.student_id},
        "examId": exam_id,
        "progress": progress,
        "submitted": student.submitted,
    })), &[], 3000).await;
}

#[tokio::main(flavor = "multi_thread", worker_threads = 8)]
async fn main() {
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let paper_path = workspace.join("测试试卷.md");
    let private: Paper =
        parse_paper(&std::fs::read_to_string(&paper_path).expect("读取测试试卷.md失败"))
            .expect("解析试卷失败");
    let questions = all_questions(&private);
    let public = public_paper(&private);
    let student_count = 25 + (Uuid::new_v4().as_u128() as usize % 26);
    let mut students: Vec<SimStudent> = (0..student_count - 1)
        .map(|index| SimStudent {
            class_id: "2401".into(),
            name: format!("随机学生{:02}", index + 1),
            student_id: format!("{:02}", index + 1),
            client_id: format!("random-questions-{student_count}-{}", index + 1),
            candidate_id: Uuid::new_v4().to_string(),
            should_submit: index < 20,
            submitted: false,
            index,
        })
        .collect();
    let manual = SimStudent {
        class_id: "2401".into(),
        name: format!("随机学生{student_count:02}"),
        student_id: format!("{student_count:02}"),
        client_id: format!("manual-{student_count}"),
        candidate_id: Uuid::new_v4().to_string(),
        should_submit: false,
        submitted: false,
        index: student_count - 1,
    };

    println!(
        "等待服务端试卷就绪（请先在服务端导入 {}）...",
        paper_path.display()
    );
    let paper = loop {
        if let Ok(value) =
            http_request_json("127.0.0.1", "/api/paper", "GET", None, &[], 1200).await
        {
            break value;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    };
    let exam_id = paper
        .get("examId")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let logins: Vec<_> = students.iter().map(|student| {
        let student_body = json!({"candidateId": student.candidate_id, "classId": student.class_id, "name": student.name, "studentId": student.student_id});
        let exam_id = exam_id.clone();
        let client_id = student.client_id.clone();
        async move {
            let _ = http_request_json("127.0.0.1", "/api/login", "POST", Some(&json!({
                "clientId": client_id, "student": student_body, "examId": exam_id,
            })), &[], 3000).await;
        }
    }).collect();
    join_all(logins).await;

    for student in &students {
        let answered: Vec<&str> = questions
            .iter()
            .enumerate()
            .filter(|(qi, q)| {
                student.should_submit
                    || random_value(student.index, *qi, 0) % 2 == 0
                    || q.id.as_str() != questions[0].id.as_str()
            })
            .map(|(_, q)| q.id.as_str())
            .collect();
        let progress: Map<String, Value> = private
            .sections
            .iter()
            .map(|section| {
                let count = section
                    .questions
                    .iter()
                    .filter(|q| answered.contains(&q.id.as_str()))
                    .count();
                (
                    section.key.clone(),
                    json!({"answered": count, "total": section.questions.len()}),
                )
            })
            .collect();
        post_heartbeat(student, &exam_id, &Value::Object(progress)).await;
    }

    let temp = std::env::temp_dir().join(format!("mocha-sim-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&temp);
    for student in students.iter_mut().filter(|s| s.should_submit) {
        let file = temp.join(format!("{}.sqlite3", student.client_id));
        let db_student = mocha_core::exam::student_from_json(&json!({
            "candidateId": student.candidate_id, "classId": student.class_id,
            "name": student.name, "studentId": student.student_id,
        }));
        create_submission_database(
            &file,
            &public,
            &exam_id,
            &db_student,
            &answers_for(student, &questions),
        )
        .unwrap();
        if let Ok(body) = std::fs::read(&file) {
            let _ = http_request_raw(
                "127.0.0.1",
                &format!("/api/results/{}", student.class_id),
                "PUT",
                &[
                    ("Content-Type".into(), "application/octet-stream".into()),
                    ("X-Exam-Client".into(), student.client_id.clone()),
                    ("X-Exam-Id".into(), exam_id.clone()),
                    ("X-Candidate-Id".into(), student.candidate_id.clone()),
                ],
                Some(body),
                15000,
            )
            .await;
        }
        let _ = std::fs::remove_file(&file);
        student.submitted = true;
    }
    let _ = std::fs::remove_dir(&temp);

    let client_candidates = [
        workspace.join("dist/client/摩卡局域网考试系统-客户端.exe"),
        workspace.join("target/x86_64-pc-windows-gnu/debug/mocha-client.exe"),
        workspace.join("target/x86_64-pc-windows-gnu/release/mocha-client.exe"),
    ];
    if !std::env::args().any(|arg| arg == "--no-client") {
        if let Some(exe) = client_candidates.iter().find(|p| p.is_file()) {
            match std::process::Command::new(exe).spawn() {
                Ok(_) => println!("已启动 1 个真实客户端。"),
                Err(error) => eprintln!("启动真实客户端失败：{error}"),
            }
        }
    }

    println!(
        "模拟完成：共 {student_count} 名考生，{} 人自动登录，20 人已提交。",
        student_count - 1
    );
    println!(
        "手动登录信息：班级 {}，姓名 {}，学号 {}。按 Ctrl+C 停止模拟心跳。",
        manual.class_id, manual.name, manual.student_id
    );

    let mut interval = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = interval.tick() => {
                for student in &students {
                    let progress: Map<String, Value> = private.sections.iter().map(|section| {
                        let count = if student.submitted { section.questions.len() } else {
                            section.questions.iter().filter(|q| random_value(student.index, q.number - 1, 0) % 2 == 0).count()
                        };
                        (section.key.clone(), json!({"answered": count, "total": section.questions.len()}))
                    }).collect();
                    post_heartbeat(student, &exam_id, &Value::Object(progress)).await;
                }
            }
        }
    }
}
