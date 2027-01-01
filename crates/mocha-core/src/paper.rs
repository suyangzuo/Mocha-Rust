use anyhow::{anyhow, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TypeDefinition {
    pub key: String,
    pub label: String,
    pub aliases: Vec<String>,
}

pub fn type_definitions() -> Vec<TypeDefinition> {
    [
        ("single", "单选题", &["单选题", "单项选择题"][..]),
        ("multiple", "多选题", &["多选题", "多项选择题"][..]),
        ("judge", "判断题", &["判断题"][..]),
        ("blank", "填空题", &["填空题"][..]),
        ("essay", "简答题", &["简答题"][..]),
    ]
    .into_iter()
    .map(|(key, label, aliases)| TypeDefinition {
        key: key.to_string(),
        label: label.to_string(),
        aliases: aliases.iter().map(|s| s.to_string()).collect(),
    })
    .collect()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OptionItem {
    pub key: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub id: String,
    #[serde(rename = "type")]
    pub question_type: String,
    pub type_label: String,
    pub number: usize,
    pub text: String,
    pub options: Vec<OptionItem>,
    pub blank_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blank_answers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Section {
    pub key: String,
    pub label: String,
    pub questions: Vec<Question>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Paper {
    pub title: String,
    pub total_score: f64,
    pub sections: Vec<Section>,
}

static HEADING_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s{0,3}#{1,6}\s+").unwrap());
static LIST_PREFIX_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*[-+*]\s+").unwrap());
static WHITESPACE_PREFIX_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s+").unwrap());
static COMMENT_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<!--[\s\S]*?-->").unwrap());
static COMMENT_ONLY_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)^\s*<!--.*?-->\s*$").unwrap());
static NONSPACE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\S").unwrap());
static QUESTION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(\d+)[、.．]\s+(.+)$").unwrap());
static NESTED_QUESTION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s+[-+*]\s+(.+)$").unwrap());
static OPTION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(?:[-+*]\s*)?([A-Ha-h])(?:[、.．:：]\s*|\s+)(.+)$").unwrap());
static PAIR_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"（[^（）]*）|\([^()]*\)").unwrap());
static UNDERSCORE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"_{2,}").unwrap());

static TYPE_MATCHERS: LazyLock<Vec<(TypeDefinition, Vec<Regex>)>> = LazyLock::new(|| {
    type_definitions()
        .into_iter()
        .map(|definition| {
            let regexes = definition
                .aliases
                .iter()
                .map(|alias| {
                    Regex::new(&format!(
                        r"^(?:[一二三四五六七八九十\d]+(?:[、.．]|\s)?\s*)?{}(?:\s|$|[（(])",
                        regex::escape(alias)
                    ))
                    .unwrap()
                })
                .collect();
            (definition, regexes)
        })
        .collect()
});
static SECTION_SCORE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[（(]\s*(?:单题分值|每题分值|分值)\s*[：:]\s*([^）)]+?)\s*[）)]").unwrap()
});
static ANSWER_COMMENT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<!--\s*答案\s*[：:]\s*(.*?)\s*-->").unwrap());
static SCORE_COMMENT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)<!--\s*分值\s*[：:]\s*(.*?)\s*-->").unwrap());

fn section_score(line: &str) -> Result<Option<f64>> {
    if let Some(captures) = SECTION_SCORE_RE.captures(line) {
        let raw = captures[1].trim();
        let value = raw.parse::<f64>().unwrap_or(f64::NAN);
        if !value.is_finite() || value <= 0.0 {
            return Err(anyhow!("题型分值无效：{raw}"));
        }
        return Ok(Some(value));
    }
    Ok(None)
}

fn detect_type(line: &str) -> Option<TypeDefinition> {
    let clean = HEADING_RE.replace(line, "");
    let clean = LIST_PREFIX_RE.replace(&clean, "");
    let clean = COMMENT_RE.replace_all(&clean, "");
    let clean = clean.trim();
    for (definition, regexes) in TYPE_MATCHERS.iter() {
        if regexes.iter().any(|re| re.is_match(clean)) {
            return Some(definition.clone());
        }
    }
    None
}

fn clean_comment_value(line: &str, name: &str) -> Option<String> {
    let re = match name {
        "答案" => &*ANSWER_COMMENT_RE,
        "分值" => &*SCORE_COMMENT_RE,
        _ => return None,
    };
    re.captures(line)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().trim().to_string())
}

pub fn blank_count(text: &str) -> usize {
    PAIR_RE.find_iter(text).count() + UNDERSCORE_RE.find_iter(text).count()
}

fn normalize_option(line: &str) -> Option<OptionItem> {
    let captures = OPTION_RE.captures(line)?;
    Some(OptionItem {
        key: captures.get(1)?.as_str().to_uppercase(),
        text: captures.get(2)?.as_str().trim().to_string(),
    })
}

fn make_question(
    definition: &TypeDefinition,
    number: usize,
    first_text: &str,
    score: f64,
) -> Question {
    Question {
        id: format!("{}-{}", definition.key, number),
        question_type: definition.key.clone(),
        type_label: definition.label.clone(),
        number,
        text: first_text.trim().to_string(),
        options: Vec::new(),
        blank_count: 0,
        answer: None,
        blank_answers: Vec::new(),
        keywords: Vec::new(),
        score,
    }
}

fn finalize_question(question: &mut Question, raw_lines: &[String]) -> Result<()> {
    let mut text_lines = Vec::with_capacity(raw_lines.len() + 1);
    text_lines.push(question.text.clone());
    text_lines.extend(raw_lines.iter().cloned());
    question.text = text_lines.join("\n").trim().to_string();
    if question.text.is_empty() {
        return Err(anyhow!(
            "{}第 {} 题缺少题干",
            question.type_label,
            question.number
        ));
    }
    let count = blank_count(&question.text);
    question.blank_count = if question.question_type == "essay" {
        count.max(1)
    } else {
        count
    };
    if question.question_type == "single" && question.blank_count != 1 {
        return Err(anyhow!(
            "单选题第 {} 题必须且只能包含一对配对圆括号",
            question.number
        ));
    }
    if question.question_type == "blank" && question.blank_count < 1 {
        return Err(anyhow!(
            "填空题第 {} 题必须包含配对圆括号或连续下划线",
            question.number
        ));
    }
    if question.question_type == "blank" {
        if question.blank_answers.is_empty() {
            return Err(anyhow!(
                "填空题第 {} 题缺少答案注释（每空一行 <!-- 答案：... -->）",
                question.number
            ));
        }
        if question.blank_answers.len() != question.blank_count {
            return Err(anyhow!(
                "填空题第 {} 题有 {} 个空，但有 {} 行答案（每空一行答案）",
                question.number,
                question.blank_count,
                question.blank_answers.len()
            ));
        }
    }
    if question.question_type == "essay" {
        if let Some(answer) = &question.answer {
            question.keywords = PAIR_RE
                .find_iter(answer)
                .map(|m| {
                    let text = m.as_str();
                    text.trim_start_matches(['（', '('])
                        .trim_end_matches(['）', ')'])
                        .trim()
                        .to_string()
                })
                .filter(|s| !s.is_empty())
                .collect();
        }
        if question.keywords.is_empty() {
            return Err(anyhow!(
                "简答题第 {} 题的答案中需用（）或()标出至少一个关键词",
                question.number
            ));
        }
    }
    if matches!(
        question.question_type.as_str(),
        "single" | "multiple" | "judge"
    ) && question.answer.as_deref().unwrap_or("").is_empty()
    {
        return Err(anyhow!(
            "{}第 {} 题缺少答案注释",
            question.type_label,
            question.number
        ));
    }
    if (question.question_type == "single" || question.question_type == "multiple")
        && question.options.len() < 2
    {
        return Err(anyhow!(
            "{}第 {} 题至少需要两个选项",
            question.type_label,
            question.number
        ));
    }
    Ok(())
}

pub fn parse_paper(markdown: &str) -> Result<Paper> {
    if markdown.trim().is_empty() {
        return Err(anyhow!("试卷内容为空"));
    }
    let normalized = markdown
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut sections: Vec<Section> = Vec::new();
    let mut current_question: Option<Question> = None;
    let mut current_extra_lines: Vec<String> = Vec::new();
    let mut current_def: Option<TypeDefinition> = None;
    let mut current_score: Option<f64> = None;
    let mut list_section = false;

    for line in normalized.split('\n') {
        let type_def = detect_type(line);
        let heading = HEADING_RE.is_match(line);
        let top_level_list_type =
            LIST_PREFIX_RE.is_match(line) && !WHITESPACE_PREFIX_RE.is_match(line);
        if let Some(def) = type_def.filter(|_| heading || top_level_list_type) {
            if let Some(mut q) = current_question.take() {
                finalize_question(&mut q, &current_extra_lines)?;
                current_extra_lines.clear();
                if let Some(section) = sections.last_mut() {
                    section.questions.push(q);
                }
            }
            current_score = section_score(line)?;
            current_def = Some(def.clone());
            sections.push(Section {
                key: def.key,
                label: def.label,
                questions: Vec::new(),
            });
            list_section = top_level_list_type;
            continue;
        }
        if sections.is_empty() || current_def.is_none() {
            continue;
        }
        if heading || (list_section && NONSPACE_RE.is_match(line) && LIST_PREFIX_RE.is_match(line))
        {
            if let Some(mut q) = current_question.take() {
                finalize_question(&mut q, &current_extra_lines)?;
                current_extra_lines.clear();
                if let Some(section) = sections.last_mut() {
                    section.questions.push(q);
                }
            }
            current_def = None;
            current_score = None;
            list_section = false;
            continue;
        }

        let question_text = QUESTION_RE
            .captures(line)
            .and_then(|c| c.get(2))
            .map(|m| m.as_str().trim().to_string());
        let nested_text = if list_section && normalize_option(line).is_none() {
            NESTED_QUESTION_RE
                .captures(line)
                .and_then(|c| c.get(1))
                .map(|m| m.as_str().trim().to_string())
        } else {
            None
        };
        if let Some(first) = question_text.or(nested_text) {
            if let Some(mut q) = current_question.take() {
                finalize_question(&mut q, &current_extra_lines)?;
                current_extra_lines.clear();
                sections.last_mut().unwrap().questions.push(q);
            }
            let number = sections.last().unwrap().questions.len() + 1;
            current_question = Some(make_question(
                current_def.as_ref().unwrap(),
                number,
                &first,
                current_score.unwrap_or(10.0),
            ));
            continue;
        }

        let Some(question) = current_question.as_mut() else {
            continue;
        };
        if let Some(answer) = clean_comment_value(line, "答案") {
            if question.question_type == "blank" {
                question.blank_answers.push(answer);
            } else {
                question.answer = Some(answer);
            }
        }
        if let Some(score_text) = clean_comment_value(line, "分值") {
            let value = score_text.parse::<f64>().unwrap_or(f64::NAN);
            if !value.is_finite() || value <= 0.0 {
                return Err(anyhow!(
                    "{}第 {} 题分值无效",
                    question.type_label,
                    question.number
                ));
            }
            if current_score.is_none() {
                question.score = value;
            }
        }
        if COMMENT_ONLY_RE.is_match(line) {
            continue;
        }
        if let Some(option) = normalize_option(line) {
            if matches!(question.question_type.as_str(), "single" | "multiple") {
                question.options.push(option);
                continue;
            }
        }
        if !line.trim().is_empty() {
            current_extra_lines.push(line.trim().to_string());
        }
    }

    if let Some(mut q) = current_question.take() {
        finalize_question(&mut q, &current_extra_lines)?;
        if let Some(section) = sections.last_mut() {
            section.questions.push(q);
        }
    }

    sections.retain(|s| !s.questions.is_empty());
    if sections.is_empty() {
        return Err(anyhow!("未识别到任何题目"));
    }
    let total_score = sections
        .iter()
        .flat_map(|s| s.questions.iter())
        .map(|q| q.score)
        .sum();
    Ok(Paper {
        title: "考试试卷".to_string(),
        total_score,
        sections,
    })
}

pub fn public_paper(paper: &Paper) -> Paper {
    let mut public = paper.clone();
    for section in &mut public.sections {
        for question in &mut section.questions {
            question.answer = None;
            question.blank_answers.clear();
            question.keywords.clear();
        }
    }
    public
}

pub fn all_questions(paper: &Paper) -> Vec<&Question> {
    paper
        .sections
        .iter()
        .flat_map(|s| s.questions.iter())
        .collect()
}

pub fn extract_subject(markdown: &str, file_path: &str) -> String {
    for pattern in [
        r"(?m)^\s*(?:课程名称|适用课程)\s*[：:]\s*(.+?)\s*$",
        r"(?m)^\s*#\s+(.+?)\s*$",
    ] {
        if let Ok(re) = Regex::new(pattern) {
            if let Some(value) = re.captures(markdown).and_then(|c| c.get(1)) {
                return value.as_str().trim().to_string();
            }
        }
    }
    std::path::Path::new(file_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("考试试卷")
        .to_string()
}
