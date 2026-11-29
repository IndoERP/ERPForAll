// SPDX-License-Identifier: MIT OR Apache-2.0
use std::{fs, path::Path};

use lopdf::{
    Document, Object, Stream,
    content::{Content, Operation},
    dictionary,
};
use serde_json::{Value, json};

use crate::run;

// Helvetica text and an image-only page exercise the same PDF paths as imported files.
pub(super) fn fixture_pdf(pages: &[Option<&str>]) -> Vec<u8> {
    let mut doc = Document::with_version("1.7");
    let tree = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let image = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => 2,
            "Height" => 2,
            "BitsPerComponent" => 8,
            "ColorSpace" => "DeviceGray",
        },
        vec![0, 255, 0, 255],
    ));
    let kids: Vec<_> = pages
        .iter()
        .map(|text| {
            let operations = if let Some(text) = text {
                vec![
                    Operation::new("BT", vec![]),
                    Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), 24.into()]),
                    Operation::new("Td", vec![12.into(), 60.into()]),
                    Operation::new("Tj", vec![Object::string_literal(*text)]),
                    Operation::new("ET", vec![]),
                ]
            } else {
                vec![
                    Operation::new(
                        "cm",
                        vec![
                            48.into(),
                            0.into(),
                            0.into(),
                            48.into(),
                            12.into(),
                            24.into(),
                        ],
                    ),
                    Operation::new("Do", vec![Object::Name(b"Scan".to_vec())]),
                ]
            };
            let content = Content { operations }.encode().unwrap();
            let content = doc.add_object(Stream::new(dictionary! {}, content));
            Object::Reference(doc.add_object(dictionary! {
                "Type" => "Page",
                "Parent" => tree,
                "Contents" => content,
                "Resources" => dictionary! {
                    "Font" => dictionary! { "F1" => font },
                    "XObject" => dictionary! { "Scan" => image },
                },
            }))
        })
        .collect();
    doc.objects.insert(
        tree,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "MediaBox" => vec![0.into(), 0.into(), 180.into(), 96.into()],
            "Count" => u32::try_from(kids.len()).unwrap(),
            "Kids" => kids,
        }),
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
    doc.trailer.set("Root", root);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

fn write_request(directory: &Path, request: Value) -> (std::path::PathBuf, std::path::PathBuf) {
    let request_path = directory.join("request.json");
    fs::write(&request_path, serde_json::to_vec(&request).unwrap()).unwrap();
    (request_path, directory.join("result.json"))
}

fn pdf_input(directory: &Path, file: &str, pages: &[Option<&str>]) -> std::path::PathBuf {
    let path = directory.join(file);
    fs::write(&path, fixture_pdf(pages)).unwrap();
    path
}

fn response(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn digital_pdf_produces_text_with_no_model_directory() {
    let work = tempfile::tempdir().unwrap();
    let input = pdf_input(work.path(), "input.pdf", &[Some("Quarterly invoice")]);
    let (request, result) = write_request(
        work.path(),
        json!({
            "operation": "extract_text",
            "input": input,
            "media_type": "application/pdf",
            "engine": "unlimited-ocr-2",
        }),
    );
    run(&request, &result).unwrap();
    assert_eq!(
        response(&result),
        json!({
            "text": "Quarterly invoice",
            "pages": [{"page": 1, "text": "Quarterly invoice", "source": "text_layer"}],
        }),
    );
}

#[test]
fn worker_merges_in_request_order() {
    let work = tempfile::tempdir().unwrap();
    let input_a = pdf_input(work.path(), "input-a.pdf", &[Some("First source")]);
    let input_b = pdf_input(work.path(), "input-b.pdf", &[Some("Second source")]);
    let (request, result) = write_request(
        work.path(),
        json!({"operation": "merge", "inputs": [input_b, input_a]}),
    );
    run(&request, &result).unwrap();
    assert_eq!(response(&result), json!({"outputs": ["output-1.pdf"]}));
    let merged = Document::load(work.path().join("output-1.pdf")).unwrap();
    assert_eq!(merged.get_pages().len(), 2);
    assert_eq!(merged.extract_text(&[1]).unwrap().trim(), "Second source");
    assert_eq!(merged.extract_text(&[2]).unwrap().trim(), "First source");
}

#[test]
fn worker_splits_groups_and_rejects_page_gaps() {
    let work = tempfile::tempdir().unwrap();
    let input = pdf_input(
        work.path(),
        "input.pdf",
        &[Some("First page"), Some("Second page"), Some("Third page")],
    );
    let (request, result) = write_request(
        work.path(),
        json!({"operation": "split", "input": input, "groups": [[1], [3]]}),
    );
    assert!(
        run(&request, &result)
            .unwrap_err()
            .to_string()
            .contains("partition")
    );
    assert!(!result.exists());
    assert!(!work.path().join("output-1.pdf").exists());

    let (request, result) = write_request(
        work.path(),
        json!({"operation": "split", "input": input, "groups": [[1, 2], [3]]}),
    );
    run(&request, &result).unwrap();
    assert_eq!(
        response(&result),
        json!({"outputs": ["output-1.pdf", "output-2.pdf"]}),
    );
    let first = Document::load(work.path().join("output-1.pdf")).unwrap();
    let second = Document::load(work.path().join("output-2.pdf")).unwrap();
    assert_eq!(first.get_pages().len(), 2);
    assert_eq!(second.get_pages().len(), 1);
    assert_eq!(second.extract_text(&[1]).unwrap().trim(), "Third page");
}

#[test]
fn worker_rotates_selected_pages() {
    let work = tempfile::tempdir().unwrap();
    let input = pdf_input(work.path(), "input.pdf", &[Some("First"), Some("Second")]);
    let (request, result) = write_request(
        work.path(),
        json!({"operation": "rotate", "input": input, "pages": [2], "degrees": 90}),
    );
    run(&request, &result).unwrap();
    let pdf = Document::load(work.path().join("output-1.pdf")).unwrap();
    let pages = pdf.get_pages();
    let first = pdf.get_dictionary(pages[&1]).unwrap();
    let second = pdf.get_dictionary(pages[&2]).unwrap();
    assert!(!first.has(b"Rotate"));
    assert_eq!(second.get(b"Rotate").unwrap().as_i64().unwrap(), 90);
}

#[test]
fn split_cleans_up_earlier_outputs_after_a_write_failure() {
    let work = tempfile::tempdir().unwrap();
    let input = pdf_input(work.path(), "input.pdf", &[Some("First"), Some("Second")]);
    let existing = work.path().join("output-2.pdf");
    fs::write(&existing, b"keep this file").unwrap();
    let (request, result) = write_request(
        work.path(),
        json!({"operation": "split", "input": input, "groups": []}),
    );
    assert!(run(&request, &result).is_err());
    assert!(!result.exists());
    assert!(!work.path().join("output-1.pdf").exists());
    assert_eq!(fs::read(existing).unwrap(), b"keep this file");
}
