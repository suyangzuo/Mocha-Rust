use crate::exam::js_number_string;
use std::collections::BTreeMap;

#[derive(Debug, Clone)]
pub struct ExportType {
    pub label: String,
    pub total: usize,
    pub correct: usize,
    pub incorrect: usize,
    pub earned: f64,
    pub maximum: f64,
}

#[derive(Debug, Clone)]
pub struct ExportStudent {
    pub class_id: String,
    pub name: String,
    pub student_id: String,
    pub submitted: bool,
    pub score: Option<i64>,
    pub total_score: f64,
    pub types: Vec<ExportType>,
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                0xedb8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            };
        }
    }
    crc ^ 0xffff_ffff
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn zip_stored(entries: &[(&str, String)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, content) in entries {
        let offset = out.len() as u32;
        let name_bytes = name.as_bytes();
        let content_bytes = content.as_bytes();
        let checksum = crc32(content_bytes);

        let mut local = [0u8; 30];
        local[0..4].copy_from_slice(&0x0403_4b50u32.to_le_bytes());
        local[4..6].copy_from_slice(&20u16.to_le_bytes());
        local[6..8].copy_from_slice(&0x0800u16.to_le_bytes());
        local[8..10].copy_from_slice(&0u16.to_le_bytes());
        local[10..12].copy_from_slice(&0u16.to_le_bytes());
        local[12..14].copy_from_slice(&0x2821u16.to_le_bytes());
        local[14..18].copy_from_slice(&checksum.to_le_bytes());
        local[18..22].copy_from_slice(&(content_bytes.len() as u32).to_le_bytes());
        local[22..26].copy_from_slice(&(content_bytes.len() as u32).to_le_bytes());
        local[26..28].copy_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&local);
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(content_bytes);

        let mut head = [0u8; 46];
        head[0..4].copy_from_slice(&0x0201_4b50u32.to_le_bytes());
        head[4..6].copy_from_slice(&20u16.to_le_bytes());
        head[6..8].copy_from_slice(&20u16.to_le_bytes());
        head[8..10].copy_from_slice(&0x0800u16.to_le_bytes());
        head[10..12].copy_from_slice(&0u16.to_le_bytes());
        head[12..14].copy_from_slice(&0u16.to_le_bytes());
        head[14..16].copy_from_slice(&0x2821u16.to_le_bytes());
        head[16..20].copy_from_slice(&checksum.to_le_bytes());
        head[20..24].copy_from_slice(&(content_bytes.len() as u32).to_le_bytes());
        head[24..28].copy_from_slice(&(content_bytes.len() as u32).to_le_bytes());
        head[28..30].copy_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        head[42..46].copy_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(&head);
        central.extend_from_slice(name_bytes);
    }
    let central_offset = out.len() as u32;
    let central_size = central.len() as u32;
    out.extend_from_slice(&central);
    push_u32(&mut out, 0x0605_4b50);
    push_u16(&mut out, 0);
    push_u16(&mut out, 0);
    push_u16(&mut out, entries.len() as u16);
    push_u16(&mut out, entries.len() as u16);
    push_u32(&mut out, central_size);
    push_u32(&mut out, central_offset);
    push_u16(&mut out, 0);
    out
}

fn xml(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

fn table_cell(value: &str, width: usize, header: bool) -> String {
    let properties = if header { "<w:rPr><w:b /></w:rPr>" } else { "" };
    let shading = if header {
        "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"EAF1FB\" />"
    } else {
        ""
    };
    format!("<w:tc><w:tcPr><w:tcW w:w=\"{width}\" w:type=\"dxa\" />{shading}</w:tcPr><w:p><w:r>{properties}<w:t xml:space=\"preserve\">{}</w:t></w:r></w:p></w:tc>", xml(value))
}

fn table_row(values: &[String], widths: &[usize], header: bool) -> String {
    let cells: String = values
        .iter()
        .zip(widths.iter())
        .map(|(v, &w)| table_cell(v, w, header))
        .collect();
    format!("<w:tr>{cells}</w:tr>")
}

fn table(rows: &str, widths: &[usize]) -> String {
    let total_width: usize = widths.iter().sum();
    let grid: String = widths
        .iter()
        .map(|w| format!("<w:gridCol w:w=\"{w}\" />"))
        .collect();
    format!("<w:tbl><w:tblPr><w:tblW w:w=\"{total_width}\" w:type=\"dxa\" /><w:tblBorders><w:top w:val=\"single\" w:sz=\"4\" w:color=\"000000\" /><w:left w:val=\"single\" w:sz=\"4\" w:color=\"000000\" /><w:bottom w:val=\"single\" w:sz=\"4\" w:color=\"000000\" /><w:right w:val=\"single\" w:sz=\"4\" w:color=\"000000\" /><w:insideH w:val=\"single\" w:sz=\"4\" w:color=\"000000\" /><w:insideV w:val=\"single\" w:sz=\"4\" w:color=\"000000\" /></w:tblBorders><w:tblCellMar><w:top w:w=\"120\" w:type=\"dxa\" /><w:left w:w=\"160\" w:type=\"dxa\" /><w:bottom w:w=\"120\" w:type=\"dxa\" /><w:right w:w=\"160\" w:type=\"dxa\" /></w:tblCellMar></w:tblPr><w:tblGrid>{grid}</w:tblGrid>{rows}</w:tbl>")
}

fn paragraph(value: &str, bold: bool, size: u32) -> String {
    let bold_tag = if bold { "<w:b />" } else { "" };
    format!("<w:p><w:pPr><w:spacing w:after=\"120\" /></w:pPr><w:r><w:rPr>{bold_tag}<w:sz w:val=\"{size}\" /></w:rPr><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>", xml(value))
}

fn create_docx(content: &str) -> Vec<u8> {
    let document_xml = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{content}<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\" /><w:pgMar w:top=\"1134\" w:right=\"1134\" w:bottom=\"1134\" w:left=\"1134\" /></w:sectPr></w:body></w:document>");
    zip_stored(&[
        ("[Content_Types].xml", "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\" /><Default Extension=\"xml\" ContentType=\"application/xml\" /><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\" /></Types>".to_string()),
        ("_rels/.rels", "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\" /></Relationships>".to_string()),
        ("word/document.xml", document_xml),
    ])
}

pub fn create_grades_docx(students: &[ExportStudent]) -> Vec<u8> {
    let widths = [2400, 4000, 2400];
    let mut rows = table_row(
        &["学号".into(), "姓名".into(), "成绩".into()],
        &widths,
        true,
    );
    for student in students {
        let score = if student.submitted {
            student
                .score
                .map(|s| s.to_string())
                .unwrap_or_else(|| "null".into())
        } else {
            "未提交".into()
        };
        rows.push_str(&table_row(
            &[student.student_id.clone(), student.name.clone(), score],
            &widths,
            false,
        ));
    }
    create_docx(&table(&rows, &widths))
}

pub fn create_quality_analysis_docx(subject: &str, students: &[ExportStudent]) -> Vec<u8> {
    let prompt = "根据本文档的\"考试成绩详情\"，帮我生成这次考试的质量分析，共分4个模块：试题评析、答题分析、分析结论、改进措施；每个模块50-100个字";
    let mut content = String::new();
    content.push_str(&paragraph("质量分析提示词", true, 32));
    content.push_str(&paragraph(prompt, false, 22));
    content.push_str(&paragraph("考试成绩详情", true, 32));
    content.push_str(&paragraph(&format!("科目名称：{subject}"), false, 22));

    let mut by_class: BTreeMap<&str, Vec<&ExportStudent>> = BTreeMap::new();
    for student in students {
        by_class
            .entry(student.class_id.as_str())
            .or_default()
            .push(student);
    }

    let type_count = students.first().map(|s| s.types.len()).unwrap_or(0);
    let type_width = if type_count > 0 {
        (4400 / type_count).max(700)
    } else {
        4400
    };
    let mut widths = vec![1100, 1500];
    for _ in 0..type_count {
        widths.push(type_width);
    }
    widths.push(1400);
    widths.push(1200);

    for (class_id, members) in by_class {
        content.push_str(&paragraph(&format!("班级：{class_id}"), true, 24));
        let mut headers = vec!["学号".to_string(), "姓名".to_string()];
        if let Some(first) = members.first() {
            for kind in &first.types {
                headers.push(format!("{}正确数/题量", kind.label));
            }
        }
        headers.push("正确率".into());
        headers.push("总分".into());
        let mut rows = table_row(&headers, &widths, true);

        for student in members {
            let mut values = vec![student.student_id.clone(), student.name.clone()];
            for kind in &student.types {
                values.push(format!("{}/{}", kind.correct, kind.total));
            }
            if student.submitted {
                let total_questions: usize = student.types.iter().map(|t| t.total).sum();
                let total_correct: usize = student.types.iter().map(|t| t.correct).sum();
                let rate = if total_questions > 0 {
                    let pct = ((total_correct as f64 / total_questions as f64) * 1000.0).round()
                        / 10.0;
                    format!("{}%", js_number_string(pct))
                } else {
                    "0%".into()
                };
                let score = student
                    .score
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "null".into());
                values.push(rate);
                values.push(score);
            } else {
                values.push("未提交".into());
                values.push("未提交".into());
            }
            rows.push_str(&table_row(&values, &widths, false));
        }
        content.push_str(&table(&rows, &widths));
    }
    create_docx(&content)
}

pub fn unzip_stored_entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut result = Vec::new();
    let mut offset = 0usize;
    while offset + 30 <= bytes.len()
        && u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap()) == 0x0403_4b50
    {
        let size = u32::from_le_bytes(bytes[offset + 18..offset + 22].try_into().unwrap()) as usize;
        let name_len =
            u16::from_le_bytes(bytes[offset + 26..offset + 28].try_into().unwrap()) as usize;
        let extra_len =
            u16::from_le_bytes(bytes[offset + 28..offset + 30].try_into().unwrap()) as usize;
        let name_start = offset + 30;
        let content_start = name_start + name_len + extra_len;
        let name = String::from_utf8_lossy(&bytes[name_start..name_start + name_len]).to_string();
        result.push((name, bytes[content_start..content_start + size].to_vec()));
        offset = content_start + size;
    }
    result
}
