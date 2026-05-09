use super::*;
use image::{DynamicImage, RgbaImage};
use ratatui::{Terminal, backend::TestBackend};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{SystemTime, UNIX_EPOCH};

fn sample_page(page_number: usize) -> RenderedPdfPage {
    RenderedPdfPage {
        page_number,
        image: DynamicImage::ImageRgba8(RgbaImage::from_pixel(
            1,
            1,
            image::Rgba([255, 0, 0, 255]),
        )),
    }
}

fn sample_preview_page(page_number: usize) -> PreviewPage {
    PreviewPage {
        page_number,
        preview: Picker::halfblocks().new_resize_protocol(sample_page(page_number).image),
    }
}

fn unique_test_path(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock should be after unix epoch")
        .as_nanos();

    std::env::temp_dir().join(format!("PDFOrganizer_{name}_{nanos}"))
}

fn create_minimal_pdf(path: &Path) {
    let header = "%PDF-1.4\n";
    let objects = [
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n",
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << >> >>\nendobj\n",
        "4 0 obj\n<< /Length 0 >>\nstream\n\nendstream\nendobj\n",
    ];

    let mut pdf = String::from(header);
    let mut offsets = Vec::new();

    for object in objects {
        offsets.push(pdf.len());
        pdf.push_str(object);
    }

    let xref_offset = pdf.len();
    pdf.push_str("xref\n0 5\n0000000000 65535 f \n");

    for offset in offsets {
        pdf.push_str(&format!("{offset:010} 00000 n \n"));
    }

    pdf.push_str("trailer\n<< /Root 1 0 R /Size 5 >>\n");
    pdf.push_str(&format!("startxref\n{xref_offset}\n%%EOF\n"));

    fs::write(path, pdf).expect("test pdf should be written");
}

fn cleanup_path(path: &Path) {
    if path.is_dir() {
        let _ = fs::remove_dir_all(path);
    } else {
        let _ = fs::remove_file(path);
    }
}

#[test]
fn main_has_expected_signature() {
    let entrypoint: fn() -> io::Result<()> = main;
    let _ = entrypoint;
}

#[test]
fn state_default_uses_initial_terminal_metrics() {
    let state = State::default();

    assert_eq!(state.terminal_size.width, 100);
    assert_eq!(state.terminal_size.height, 40);
    assert_eq!(
        state.rendered_pdf_width,
        calculate_pdf_render_width(state.terminal_size.width, &state.picker)
    );
    assert_eq!(state.render_generation, 0);
    assert_eq!(state.resize_debounce_generation, 0);
    assert_eq!(state.pending_render_width, None);
}

#[test]
fn folder_picker_default_has_no_selection() {
    let folder_picker = FolderPicker::default();

    assert!(folder_picker.selected_folder.is_none());
}

#[test]
fn update_terminal_resized_tracks_pending_render_width() {
    let (sender, _) = mpsc::channel();
    let mut state = State::default();
    let size = Size::new(120, 50);

    let effect = update(&mut state, Message::TerminalResized(size), &sender);

    assert_eq!(effect, Effect::None);
    assert_eq!(state.terminal_size.width, 120);
    assert_eq!(state.terminal_size.height, 50);
    assert_eq!(
        state.pending_render_width,
        Some(calculate_pdf_render_width(size.width, &state.picker))
    );
    assert_eq!(state.resize_debounce_generation, 1);
    assert!(state.pending_resize_deadline.is_some());
}

#[test]
fn update_ignores_stale_pending_resize() {
    let (sender, _) = mpsc::channel();
    let mut state = State::default();
    state.resize_debounce_generation = 3;
    state.pending_render_width = Some(444);

    let effect = update(
        &mut state,
        Message::ApplyPendingResize {
            generation: 2,
            render_width: 444,
        },
        &sender,
    );

    assert_eq!(effect, Effect::None);
    assert_eq!(state.pending_render_width, Some(444));
    assert_eq!(state.render_generation, 0);
}

#[test]
fn update_current_pending_resize_marks_pdfs_loading() {
    let (sender, _) = mpsc::channel();
    let mut state = State::default();
    let pdf_path = PathBuf::from("example.pdf");
    state.pdfs_in_folder = vec![pdf_path.clone()];
    state.pending_render_width = Some(555);
    state.resize_debounce_generation = 1;

    let effect = update(
        &mut state,
        Message::ApplyPendingResize {
            generation: 1,
            render_width: 555,
        },
        &sender,
    );

    assert_eq!(effect, Effect::None);
    assert_eq!(state.pending_render_width, None);
    assert_eq!(state.rendered_pdf_width, 555);
    assert_eq!(state.render_generation, 1);
    assert!(matches!(
        state.pdf_renders.get(&pdf_path),
        Some(PdfRenderState::Loading)
    ));
}

#[test]
fn update_stores_successful_pdf_render_results() {
    let (sender, _) = mpsc::channel();
    let mut state = State::default();
    let pdf_path = PathBuf::from("success.pdf");
    state.render_generation = 7;

    let effect = update(
        &mut state,
        Message::PdfRendered {
            pdf_path: pdf_path.clone(),
            generation: 7,
            result: Ok(vec![sample_page(1), sample_page(2)]),
        },
        &sender,
    );

    assert_eq!(effect, Effect::None);
    match state.pdf_renders.get(&pdf_path) {
        Some(PdfRenderState::Loaded(pages)) => assert_eq!(pages.len(), 2),
        _ => panic!("expected loaded pages to be stored"),
    }
}

#[test]
fn update_stores_failed_pdf_render_results() {
    let (sender, _) = mpsc::channel();
    let mut state = State::default();
    let pdf_path = PathBuf::from("failure.pdf");
    state.render_generation = 3;

    let _ = update(
        &mut state,
        Message::PdfRendered {
            pdf_path: pdf_path.clone(),
            generation: 3,
            result: Err("boom".to_string()),
        },
        &sender,
    );

    match state.pdf_renders.get(&pdf_path) {
        Some(PdfRenderState::Failed(error)) => assert_eq!(error, "boom"),
        _ => panic!("expected failed render state to be stored"),
    }
}

#[test]
fn update_ignores_stale_pdf_render_results() {
    let (sender, _) = mpsc::channel();
    let mut state = State::default();
    let pdf_path = PathBuf::from("stale.pdf");
    state.render_generation = 5;
    state
        .pdf_renders
        .insert(pdf_path.clone(), PdfRenderState::Loading);

    let _ = update(
        &mut state,
        Message::PdfRendered {
            pdf_path: pdf_path.clone(),
            generation: 4,
            result: Ok(vec![sample_page(1)]),
        },
        &sender,
    );

    assert!(matches!(
        state.pdf_renders.get(&pdf_path),
        Some(PdfRenderState::Loading)
    ));
}

#[test]
fn draw_ui_builds_without_selected_folder() {
    let backend = TestBackend::new(100, 40);
    let mut terminal = Terminal::new(backend).expect("test terminal should be created");
    let mut state = State::default();

    terminal
        .draw(|frame| draw_ui(frame, &mut state))
        .expect("ui should draw");
}

#[test]
fn draw_ui_builds_with_rendered_preview() {
    let backend = TestBackend::new(100, 40);
    let mut terminal = Terminal::new(backend).expect("test terminal should be created");
    let mut state = State::default();
    let pdf_path = PathBuf::from("loaded.pdf");
    state.folder_picker.selected_folder = Some("C:\\temp".to_string());
    state.pdfs_in_folder.push(pdf_path.clone());
    state
        .pdf_renders
        .insert(pdf_path, PdfRenderState::Loaded(vec![sample_preview_page(1)]));

    terminal
        .draw(|frame| draw_ui(frame, &mut state))
        .expect("ui should draw");
}

#[test]
fn get_pdfs_in_folder_filters_non_pdf_files() {
    let folder = unique_test_path("filter_folder");
    fs::create_dir_all(&folder).expect("test folder should be created");
    create_minimal_pdf(&folder.join("match.pdf"));
    create_minimal_pdf(&folder.join("skip.PDF"));
    fs::write(folder.join("skip.txt"), b"ignore").expect("text file should be written");

    let pdfs = get_pdfs_in_folder(&folder.display().to_string());

    assert_eq!(pdfs.len(), 1);
    assert_eq!(
        pdfs[0].file_name().and_then(|name| name.to_str()),
        Some("match.pdf")
    );

    cleanup_path(&folder);
}

#[test]
fn calculate_pdf_render_width_uses_preview_pane_width() {
    let picker = Picker::halfblocks();
    let width = calculate_pdf_render_width(100, &picker);

    let expected_columns = 100u16
        .saturating_mul(100 - SIDEBAR_WIDTH_PERCENT)
        .saturating_div(100)
        .saturating_sub(6)
        .max(1);
    assert_eq!(width, expected_columns.saturating_mul(picker.font_size().0));
}

#[test]
fn calculate_pdf_render_width_clamps_to_one_character() {
    let picker = Picker::halfblocks();
    let width = calculate_pdf_render_width(1, &picker);

    assert_eq!(width, picker.font_size().0);
}

#[test]
fn get_pdf_pages_renders_minimal_pdf() {
    let pdf_path = unique_test_path("minimal.pdf");
    create_minimal_pdf(&pdf_path);

    let pages = get_pdf_pages(pdf_path.clone(), 200).expect("minimal pdf should render");

    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].page_number, 1);

    cleanup_path(&pdf_path);
}
