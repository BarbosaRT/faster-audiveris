use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone)]
pub struct ExtractedPage {
    pub page_number: usize,
    pub path: PathBuf,
    pub source_dpi: Option<u32>,
    pub is_1bit_pbm: bool,
}

/// Parses a page range string like "17-18", "1,3,5", or "17".
pub fn parse_page_range(spec: &str) -> Result<Vec<usize>> {
    let mut pages = Vec::new();
    for part in spec.split(',') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        if let Some((a, b)) = p.split_once('-') {
            let start: usize = a.trim().parse().with_context(|| format!("Invalid page start '{a}'"))?;
            let end: usize = b.trim().parse().with_context(|| format!("Invalid page end '{b}'"))?;
            if start == 0 || end < start {
                bail!("Invalid page range '{p}'");
            }
            for pg in start..=end {
                pages.push(pg);
            }
        } else {
            let pg: usize = p.parse().with_context(|| format!("Invalid page '{p}'"))?;
            if pg == 0 {
                bail!("Page numbers are 1-based");
            }
            pages.push(pg);
        }
    }
    if pages.is_empty() {
        bail!("Empty page specification");
    }
    Ok(pages)
}

/// Extracts pages from a PDF into `work_dir` using the fastest lossless path:
/// - Fast path: when every requested page contains exactly one 1-bit CCITT/JBIG2 scan image >= 250 DPI,
///   runs `pdfimages` to dump raw P4 `.pbm` bitmaps (~0.1 s/page at 600 DPI).
/// - Fallback: runs `pdftoppm -gray -r <dpi>` producing P5 `.pgm` grayscale files.
pub fn extract_pdf_pages(
    pdf_path: &Path,
    pages: &[usize],
    dpi: u32,
    work_dir: &Path,
) -> Result<Vec<ExtractedPage>> {
    fs::create_dir_all(work_dir)?;
    let first = *pages.iter().min().unwrap();
    let last = *pages.iter().max().unwrap();

    // Check if pages are contiguous and all single 1-bit embedded scans
    let contiguous = pages.len() == (last - first + 1)
        && pages.iter().enumerate().all(|(i, &p)| p == first + i);

    if contiguous {
        if let Ok(info_out) = Command::new("pdfimages")
            .args(["-list", "-f", &first.to_string(), "-l", &last.to_string()])
            .arg(pdf_path)
            .output()
        {
            if info_out.status.success() {
                let text = String::from_utf8_lossy(&info_out.stdout);
                let mut rows: Vec<(usize, String, u32, u32)> = Vec::new();
                for line in text.lines().skip(2) {
                    let cols: Vec<&str> = line.split_whitespace().collect();
                    if cols.len() >= 14 {
                        if let (Ok(pg), Ok(bpc), Ok(xppi)) = (
                            cols[0].parse::<usize>(),
                            cols[6].parse::<u32>(),
                            cols[12].parse::<u32>(),
                        ) {
                            rows.push((pg, cols[2].to_string(), bpc, xppi));
                        }
                    }
                }
                let all_1bit_single = rows.len() == pages.len()
                    && pages.iter().enumerate().all(|(i, &pg)| {
                        rows[i].0 == pg
                            && rows[i].1 == "image"
                            && rows[i].2 == 1
                            && rows[i].3 >= 250
                    });
                if all_1bit_single {
                    let prefix = work_dir.join("raw");
                    let status = Command::new("pdfimages")
                        .args(["-f", &first.to_string(), "-l", &last.to_string()])
                        .arg(pdf_path)
                        .arg(&prefix)
                        .status()
                        .context("Run pdfimages")?;
                    if status.success() {
                        let mut out = Vec::with_capacity(pages.len());
                        let mut ok = true;
                        for (i, &pg) in pages.iter().enumerate() {
                            let pbm = work_dir.join(format!("raw-{i:03}.pbm"));
                            if !pbm.exists() {
                                ok = false;
                                break;
                            }
                            out.push(ExtractedPage {
                                page_number: pg,
                                path: pbm,
                                source_dpi: Some(rows[i].3),
                                is_1bit_pbm: true,
                            });
                        }
                        if ok {
                            return Ok(out);
                        }
                    }
                }
            }
        }
    }

    // Fallback: pdftoppm -gray -r <dpi> per page (works for vector/color/mixed/non-contiguous PDFs)
    let mut out = Vec::with_capacity(pages.len());
    for &pg in pages {
        let prefix = work_dir.join(format!("p{pg}"));
        let status = Command::new("pdftoppm")
            .args([
                "-gray",
                "-r",
                &dpi.to_string(),
                "-f",
                &pg.to_string(),
                "-l",
                &pg.to_string(),
            ])
            .arg(pdf_path)
            .arg(&prefix)
            .status()
            .context("Run pdftoppm")?;
        if !status.success() {
            bail!("pdftoppm failed on page {pg} of {}", pdf_path.display());
        }
        // pdftoppm zero-pads page numbers depending on total page count
        let mut found = None;
        for entry in fs::read_dir(work_dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with(&format!("p{pg}-")) && name.ends_with(".pgm") {
                found = Some(entry.path());
                break;
            }
        }
        let path = found.with_context(|| format!("Missing PGM output for page {pg}"))?;
        out.push(ExtractedPage {
            page_number: pg,
            path,
            source_dpi: Some(dpi),
            is_1bit_pbm: false,
        });
    }
    Ok(out)
}
