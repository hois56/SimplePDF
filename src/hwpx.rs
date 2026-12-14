use anyhow::{ensure, Context, Result};
use rhwp::parser::{detect_format, FileFormat};
use std::path::Path;

pub fn is_hwpx(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("hwpx"))
}

pub fn to_pdf(path: &Path) -> Result<Vec<u8>> {
    let bytes = std::fs::read(path).context("HWPX 문서를 읽을 수 없습니다.")?;
    ensure!(
        detect_format(&bytes) == FileFormat::Hwpx,
        "한글 HWPX 형식의 문서가 아닙니다."
    );
    let doc = rhwp::DocumentCore::from_bytes(&bytes)?;
    doc.render_document_pdf_native()
        .context("HWPX 문서를 PDF로 변환하지 못했습니다.")
}
