//! Offline OCR for image/outline PDFs. Nothing is uploaded; Windows OCR language packs are used.
use crate::pdf::Glyph;
use anyhow::Result;
use eframe::egui::Vec2;
use image::RgbaImage;

#[cfg(not(windows))]
pub fn recognize(_bitmap: RgbaImage, _page_size: Vec2) -> Result<Vec<Glyph>> {
    anyhow::bail!("텍스트 인식은 Windows에서만 사용할 수 있습니다.")
}

#[cfg(windows)]
mod local {
    use super::*;
    use anyhow::{ensure, Context};
    use eframe::egui::{pos2, Rect};
    use std::{
        io::Write,
        os::windows::process::CommandExt,
        path::PathBuf,
        process::{Command, Stdio},
    };

    const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$stage = 'runtime'
try {
    Add-Type -AssemblyName System.Runtime.WindowsRuntime
    $null = [Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics.Imaging, ContentType=WindowsRuntime]
    $null = [Windows.Graphics.Imaging.SoftwareBitmap, Windows.Graphics.Imaging, ContentType=WindowsRuntime]
    $null = [Windows.Graphics.Imaging.BitmapPixelFormat, Windows.Graphics.Imaging, ContentType=WindowsRuntime]
    $null = [Windows.Graphics.Imaging.BitmapAlphaMode, Windows.Graphics.Imaging, ContentType=WindowsRuntime]
    $null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType=WindowsRuntime]
    $null = [Windows.Media.Ocr.OcrResult, Windows.Foundation, ContentType=WindowsRuntime]
    $asTask = [System.WindowsRuntimeSystemExtensions].GetMethods() |
        Where-Object { $_.Name -eq 'AsTask' -and $_.IsGenericMethodDefinition -and
            $_.GetParameters().Length -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' } |
        Select-Object -First 1
    function Await($op, [Type]$type) {
        $task = $asTask.MakeGenericMethod($type).Invoke($null, @($op))
        if (!$task.Wait(20000)) { throw 'timeout' }
        $task.GetAwaiter().GetResult()
    }

    $stage = 'language'
    $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
    if ($null -eq $engine) {
        foreach ($lang in [Windows.Media.Ocr.OcrEngine]::AvailableRecognizerLanguages) {
            $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($lang)
            if ($null -ne $engine) { break }
        }
    }
    if ($null -eq $engine) { throw 'language' }

    $stage = 'image'
    $mem = New-Object IO.MemoryStream
    [Console]::OpenStandardInput().CopyTo($mem)
    $mem.Position = 0
    $stream = [System.IO.WindowsRuntimeStreamExtensions]::AsRandomAccessStream($mem)
    try {
        $decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
        $limit = [Windows.Media.Ocr.OcrEngine]::MaxImageDimension
        if ($decoder.PixelWidth -gt $limit -or $decoder.PixelHeight -gt $limit) { throw 'size' }
        $bitmap = Await ($decoder.GetSoftwareBitmapAsync([Windows.Graphics.Imaging.BitmapPixelFormat]::Bgra8,
            [Windows.Graphics.Imaging.BitmapAlphaMode]::Ignore)) ([Windows.Graphics.Imaging.SoftwareBitmap])
        try {
            $stage = 'recognize'
            $result = Await ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
            $culture = [Globalization.CultureInfo]::InvariantCulture
            [Console]::WriteLine('SIMPLEPDF-WIN-OCR-1')
            foreach ($line in $result.Lines) {
                foreach ($word in $line.Words) {
                    $r = $word.BoundingRect
                    $hex = [BitConverter]::ToString([Text.Encoding]::Unicode.GetBytes($word.Text)).Replace('-', '')
                    [Console]::WriteLine(@($r.X.ToString('R', $culture), $r.Y.ToString('R', $culture),
                        $r.Width.ToString('R', $culture), $r.Height.ToString('R', $culture), $hex) -join ' ')
                }
                [Console]::WriteLine('L')
            }
            [Console]::WriteLine('END')
        } finally { $bitmap.Dispose() }
    } finally { $stream.Dispose(); $mem.Dispose() }
} catch {
    # Report only a known stage, never the OCR contents, path or exception.
    [Console]::Error.WriteLine($stage)
    exit 1
}
"#;

    /// Windows PowerShell's EncodedCommand uses base64 UTF-16LE. A fixed script and piped
    /// image avoid shell quoting, temp PDF artifacts and file execution policy changes.
    fn encoded_script(script: &str) -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut output = String::with_capacity(bytes.len().div_ceil(3) * 4);
        for c in bytes.chunks(3) {
            let b = c.get(1).copied().unwrap_or(0);
            let d = c.get(2).copied().unwrap_or(0);
            output.push(ALPHABET[(c[0] >> 2) as usize] as char);
            output.push(ALPHABET[((c[0] & 3) << 4 | (b >> 4)) as usize] as char);
            output.push(if c.len() > 1 {
                ALPHABET[((b & 15) << 2 | (d >> 6)) as usize] as char
            } else {
                '='
            });
            output.push(if c.len() > 2 {
                ALPHABET[(d & 63) as usize] as char
            } else {
                '='
            });
        }
        output
    }

    fn parse(bytes: &[u8], [w, h]: [u32; 2], page: Vec2) -> Result<Vec<Glyph>> {
        let mut rows = std::str::from_utf8(bytes)
            .context("텍스트 인식 응답을 읽지 못했습니다.")?
            .lines();
        ensure!(
            rows.next() == Some("SIMPLEPDF-WIN-OCR-1"),
            "텍스트 인식 응답이 올바르지 않습니다."
        );
        let mut glyphs = Vec::new();
        let mut sep = None;
        let scale = eframe::egui::vec2(page.x / w as f32, page.y / h as f32);
        for row in rows {
            match row {
                "END" => return Ok(glyphs),
                "L" => {
                    if !glyphs.is_empty() {
                        sep = Some('\n');
                    }
                    continue;
                }
                _ => {}
            }
            let parts: Vec<_> = row.split_ascii_whitespace().collect();
            ensure!(
                parts.len() == 5 && parts[4].len() % 4 == 0,
                "텍스트 인식 응답이 올바르지 않습니다."
            );
            let number = |i: usize| -> Result<f32> {
                Ok(parts[i]
                    .parse::<f32>()
                    .map_err(|_| anyhow::anyhow!("텍스트 인식 위치를 읽을 수 없습니다."))?)
            };
            let (x, y, width, height) = (number(0)?, number(1)?, number(2)?, number(3)?);
            if ![x, y, width, height].iter().all(|n| n.is_finite()) || width <= 0. || height <= 0. {
                continue;
            }
            let units = parts[4]
                .as_bytes()
                .chunks_exact(4)
                .map(|u| -> Result<u16> {
                    let s = std::str::from_utf8(u)
                        .context("텍스트 인식 문자 형식이 올바르지 않습니다.")?;
                    let val = u16::from_str_radix(s, 16).map_err(|_| {
                        anyhow::anyhow!("텍스트 인식 문자 형식이 올바르지 않습니다.")
                    })?;
                    Ok(val.swap_bytes())
                })
                .collect::<Result<Vec<_>>>()?;
            let chars: Vec<_> = char::decode_utf16(units)
                .filter_map(|s| s.ok())
                .filter(|c| !c.is_control())
                .collect();
            if chars.is_empty() {
                continue;
            }
            let left = x.clamp(0., w as f32);
            let right = (x + width).clamp(left, w as f32);
            let top = y.clamp(0., h as f32);
            let bottom = (y + height).clamp(top, h as f32);
            if left >= right || top >= bottom {
                continue;
            }
            if let Some(ch) = sep.take() {
                glyphs.push(Glyph {
                    ch,
                    rect: Rect::NOTHING,
                });
            }
            let portion = (right - left) / chars.len() as f32;
            glyphs.extend(chars.into_iter().enumerate().map(|(i, ch)| {
                let x = left + portion * i as f32;
                Glyph {
                    ch,
                    rect: Rect::from_min_max(
                        pos2(x * scale.x, top * scale.y),
                        pos2((x + portion) * scale.x, bottom * scale.y),
                    ),
                }
            }));
            sep = Some(' ');
        }
        anyhow::bail!("텍스트 인식 응답이 끝까지 도착하지 않았습니다.")
    }

    pub(super) fn recognize(bitmap: RgbaImage, page_size: Vec2) -> Result<Vec<Glyph>> {
        ensure!(
            page_size.is_finite()
                && page_size.min_elem() > 0.
                && bitmap.width() > 0
                && bitmap.height() > 0,
            "텍스트를 인식할 이미지 크기가 올바르지 않습니다."
        );
        // Use a bounded image even if the viewer gave us a very large scan.
        const LONG_EDGE: u32 = 3600;
        let longest = bitmap.width().max(bitmap.height());
        let bitmap = if longest > LONG_EDGE {
            let scaled =
                |n: u32| ((u64::from(n) * u64::from(LONG_EDGE) / u64::from(longest)) as u32).max(1);
            image::imageops::resize(
                &bitmap,
                scaled(bitmap.width()),
                scaled(bitmap.height()),
                image::imageops::FilterType::Triangle,
            )
        } else {
            bitmap
        };
        use image::ImageEncoder as _;
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(
                bitmap.as_raw(),
                bitmap.width(),
                bitmap.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|_| anyhow::anyhow!("인식할 페이지 이미지를 준비할 수 없습니다."))?;

        let root = std::env::var_os("SystemRoot")
            .context("Windows 텍스트 인식 실행 파일을 찾을 수 없습니다.")?;
        let exe = PathBuf::from(root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
        let mut child = Command::new(exe)
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-EncodedCommand",
            ])
            .arg(encoded_script(SCRIPT))
            .creation_flags(0x08000000) // CREATE_NO_WINDOW
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| anyhow::anyhow!("Windows 텍스트 인식을 시작할 수 없습니다."))?;
        let sent = child.stdin.take().expect("piped OCR input").write_all(&png);
        let output = child
            .wait_with_output()
            .context("Windows 텍스트 인식 응답을 읽지 못했습니다.")?;
        if !output.status.success() {
            let stage = std::str::from_utf8(&output.stderr).unwrap_or("").trim();
            match stage {
                "language" => anyhow::bail!("Windows OCR 언어가 없습니다. Windows 설정에서 한국어 등 인식 언어를 설치하세요."),
                "image" => anyhow::bail!("Windows OCR에서 페이지 이미지를 열 수 없습니다."),
                "recognize" => anyhow::bail!("Windows OCR이 이 페이지의 텍스트를 인식하지 못했습니다."),
                _ => anyhow::bail!("이 PC에서 Windows 텍스트 인식을 사용할 수 없습니다."),
            }
        }
        sent.context("인식할 페이지를 보낼 수 없습니다.")?;
        parse(&output.stdout, [bitmap.width(), bitmap.height()], page_size)
    }
}

#[cfg(windows)]
pub fn recognize(bitmap: RgbaImage, page_size: Vec2) -> Result<Vec<Glyph>> {
    local::recognize(bitmap, page_size)
}
