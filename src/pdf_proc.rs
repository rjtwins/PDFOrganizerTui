use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use image::DynamicImage;
use pdfium_render::prelude::*;

static PDFIUM_RENDER_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

#[derive(Debug, Clone)]
pub(crate) struct RenderedPdfPage {
    pub(crate) page_number: usize,
    pub(crate) image: DynamicImage,
}

pub(crate) fn get_pdfs_in_folder(folder_path: &str) -> Vec<PathBuf> {
    let mut pdf_file_paths = Vec::new();

    if let Ok(entries) = std::fs::read_dir(folder_path) {
        for entry in entries.flatten() {
            let path = entry.path();

            if path.extension().and_then(|s| s.to_str()) == Some("pdf") {
                pdf_file_paths.push(path);
            }
        }
    }

    pdf_file_paths
}

pub(crate) fn get_pdf_pages(
    file_path: PathBuf,
    render_width: u16,
) -> Result<Vec<RenderedPdfPage>, PdfiumError> {
    let render_lock = PDFIUM_RENDER_LOCK.get_or_init(|| Mutex::new(()));
    let _render_guard = render_lock.lock().expect("pdfium render lock poisoned");

    let pdfium = load_pdfium_from_runtime_location()?;
    let document = pdfium.load_pdf_from_file(file_path.as_path(), None)?;
    let render_config = PdfRenderConfig::new()
        .set_target_width(render_width.into())
        .set_maximum_height(1080)
        .rotate_if_landscape(PdfPageRenderRotation::None, true);

    let mut pages = Vec::new();

    for (index, page) in document.pages().iter().enumerate() {
        let dynamic_image = page.render_with_config(&render_config)?.as_image()?;
        let rgba_image = dynamic_image.to_rgba8();
        pages.push(RenderedPdfPage {
            page_number: index + 1,
            image: DynamicImage::ImageRgba8(rgba_image),
        });
    }

    Ok(pages)
}

fn load_pdfium_from_runtime_location() -> Result<Pdfium, PdfiumError> {
    if let Ok(executable_path) = std::env::current_exe() {
        if let Some(executable_dir) = executable_path.parent() {
            let bundled_library = Pdfium::pdfium_platform_library_name_at_path(executable_dir);

            if bundled_library.exists() {
                return match Pdfium::bind_to_library(&bundled_library) {
                    Ok(bindings) => Ok(Pdfium::new(bindings)),
                    Err(PdfiumError::PdfiumLibraryBindingsAlreadyInitialized) => {
                        Ok(Pdfium::default())
                    }
                    Err(error) => Err(error),
                };
            }
        }
    }

    match Pdfium::bind_to_system_library() {
        Ok(bindings) => Ok(Pdfium::new(bindings)),
        Err(PdfiumError::PdfiumLibraryBindingsAlreadyInitialized) => Ok(Pdfium::default()),
        Err(error) => Err(error),
    }
}
