// PDF text origins, selection, and the IME all use the same page-space geometry.
#[derive(Clone)]
struct InlineLine {
    chars: Vec<char>,
    stops: Vec<f32>,
    bounds: Rect,
    baseline: f32,
}

impl InlineLine {
    fn from_runs(runs: &[Run]) -> Self {
        let bounds = runs.iter().fold(Rect::NOTHING, |r, run| r.union(run.rect));
        let mut chars = Vec::new();
        let mut stops = Vec::new();
        for run in runs {
            let count = run.text.chars().count();
            for (i, ch) in run.text.chars().enumerate() {
                chars.push(ch);
                stops.push(run.char_starts.get(i).copied().unwrap_or_else(|| {
                    run.origin.x + (run.rect.right() - run.origin.x) * i as f32 / count as f32
                }));
            }
        }
        stops.push(bounds.right().max(*stops.last().unwrap_or(&bounds.min.x)));
        Self {
            chars,
            stops,
            bounds,
            baseline: runs[0].origin.y,
        }
    }

    fn cursor_at(lines: &[Self], point: Pos2) -> usize {
        let Some((row, line)) = lines.iter().enumerate().min_by(|(_, a), (_, b)| {
            (a.bounds.center().y - point.y)
                .abs()
                .total_cmp(&(b.bounds.center().y - point.y).abs())
        }) else {
            return 0;
        };
        let column = line
            .stops
            .windows(2)
            .position(|x| point.x < (x[0] + x[1]) * 0.5)
            .unwrap_or(line.chars.len());
        lines[..row]
            .iter()
            .map(|l| l.chars.len() + 1)
            .sum::<usize>()
            + column
    }
}

// Soft line ends occupy a space in the editable paragraph. Hard newlines come only from input.
struct InlineParagraph {
    original: String,
    original_ends: Vec<usize>,
    advances: HashMap<char, f32>,
    em: f32,
    widths: Vec<f32>,
}

struct FlowRow<'a> {
    text: &'a str,
    hard_break: bool,
}

impl InlineParagraph {
    fn new(lines: &[InlineLine], em: f32, right: f32) -> Self {
        let mut original = String::new();
        let mut original_ends = Vec::new();
        let mut samples = HashMap::<char, (f32, usize)>::new();
        for (i, line) in lines.iter().enumerate() {
            original.extend(&line.chars);
            if i + 1 < lines.len() {
                original.push(' ');
            }
            original_ends.push(original.len());
            for (&ch, stops) in line.chars.iter().zip(line.stops.windows(2)) {
                let width = stops[1] - stops[0];
                if width > 0. && width <= em * 3. {
                    let sample = samples.entry(ch).or_default();
                    sample.0 += width;
                    sample.1 += 1;
                }
            }
        }
        Self {
            original,
            original_ends,
            em,
            widths: lines
                .iter()
                .map(|line| (right - line.stops[0]).max(em))
                .collect(),
            advances: samples
                .into_iter()
                .map(|(ch, (total, n))| (ch, total / n as f32))
                .collect(),
        }
    }

    fn advance(&self, ch: char) -> f32 {
        self.advances.get(&ch).copied().unwrap_or_else(|| {
            self.em
                * if ch.is_whitespace() {
                    0.3
                } else if ch.is_ascii() {
                    0.55
                } else {
                    1.
                }
        })
    }

    fn rows<'a>(&self, text: &'a str, ratio: f32) -> Vec<FlowRow<'a>> {
        let mut rows = Vec::new();
        let mut start = 0;
        // Preserve every still-identical leading source row at its exact PDF baseline.
        if (ratio - 1.).abs() < 0.0001 {
            for &end in &self.original_ends {
                if text.get(start..end) != Some(&self.original[start..end]) {
                    break;
                }
                if end == self.original.len() && end != text.len() {
                    break;
                }
                rows.push(FlowRow {
                    text: &text[start..end],
                    hard_break: false,
                });
                start = end;
            }
            if start == text.len() && !rows.is_empty() {
                return rows;
            }
        }
        let mut paragraphs = text[start..].split('\n').peekable();
        while let Some(mut rest) = paragraphs.next() {
            loop {
                let limit = self.widths[rows.len().min(self.widths.len() - 1)] / ratio.max(0.01);
                let mut width = 0.;
                let mut space = 0;
                let mut cut = rest.len();
                for (i, ch) in rest.char_indices() {
                    width += self.advance(ch);
                    if ch.is_whitespace() {
                        space = i + ch.len_utf8();
                    } else if width > limit + 0.5 && i > 0 {
                        cut = if space > 0 { space } else { i };
                        break;
                    }
                }
                let last = cut == rest.len();
                rows.push(FlowRow {
                    text: &rest[..cut],
                    hard_break: last && paragraphs.peek().is_some(),
                });
                if last {
                    break;
                }
                rest = &rest[cut..];
            }
        }
        rows
    }

    fn pdf_text(&self, text: &str, ratio: f32) -> String {
        let rows = self.rows(text, ratio);
        rows.iter()
            .enumerate()
            .map(|(i, row)| {
                if i + 1 < rows.len() && !row.hard_break {
                    row.text.strip_suffix(' ').unwrap_or(row.text)
                } else {
                    row.text
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn inline_galley(
    ui: &Ui,
    text: &str,
    font: &FontId,
    guides: &[InlineLine],
    origin: Pos2,
    scale: f32,
    ratio: f32,
    step: f32,
    wrap: f32,
    paragraph: Option<&InlineParagraph>,
) -> std::sync::Arc<Galley> {
    let flow = paragraph.map(|p| p.rows(text, ratio));
    let display = flow.as_ref().map_or_else(
        || text.to_owned(),
        |rows| {
            rows.iter()
                .map(|row| row.text)
                .collect::<Vec<_>>()
                .join("\n")
        },
    );
    let job = egui::text::LayoutJob::simple(display, font.clone(), Color32::TRANSPARENT, wrap);
    let mut result = ui.fonts(|f| f.layout_job(job));
    if guides.is_empty() {
        return result;
    }
    let galley = std::sync::Arc::make_mut(&mut result);
    if flow.is_some() {
        let job = std::sync::Arc::make_mut(&mut galley.job);
        job.text = text.to_owned();
        job.sections[0].byte_range = 0..text.len();
    }
    let mut bounds = Rect::from_min_size(Pos2::ZERO, Vec2::ZERO);
    galley.mesh_bounds = Rect::NOTHING;
    for (n, row) in galley.rows.iter_mut().enumerate() {
        if let Some(rows) = &flow {
            row.ends_with_newline = rows[n].hard_break;
        }
        let source = &guides[n.min(guides.len() - 1)];
        let extra = n.saturating_sub(guides.len() - 1) as f32 * step;
        let baseline = (source.baseline + extra - origin.y) * scale;
        let top = baseline - (source.baseline - source.bounds.top()) * scale * ratio;
        let bottom = top + (source.bounds.height() * scale * ratio).max(1.);
        let left = (source.stops[0] - origin.x) * scale;
        let mut x = left;
        let old = &source.chars;
        let count = row.glyphs.len();
        let prefix = row
            .glyphs
            .iter()
            .zip(old)
            .take_while(|(g, c)| g.chr == **c)
            .count();
        let suffix = row.glyphs[prefix..]
            .iter()
            .rev()
            .zip(old[prefix..].iter().rev())
            .take_while(|(g, c)| g.chr == **c)
            .count();
        let mut vertices = row.visuals.mesh.vertices.chunks_exact_mut(4);
        for (i, glyph) in row.glyphs.iter_mut().enumerate() {
            let source_index = if i < prefix {
                Some(i)
            } else if i >= count - suffix {
                Some(old.len() - (count - i))
            } else {
                None
            };
            let width = source_index
                .map(|j| (source.stops[j + 1] - source.stops[j]).max(0.) * scale * ratio)
                .unwrap_or_else(|| {
                    paragraph.map_or(glyph.advance_width, |p| {
                        p.advance(glyph.chr) * scale * ratio
                    })
                });
            let pos = pos2(x, baseline);
            let delta = pos - glyph.pos;
            if !glyph.uv_rect.is_nothing() {
                // The plain layout job emits one textured quad per visible glyph.
                if let Some(quad) = vertices.next() {
                    for v in quad {
                        v.pos += delta;
                    }
                }
            }
            glyph.pos = pos;
            glyph.advance_width = width;
            x += width;
        }
        row.rect = Rect::from_min_max(pos2(left, top), pos2(x, bottom));
        row.visuals.mesh_bounds = row.visuals.mesh.calc_bounds();
        galley.mesh_bounds = galley.mesh_bounds.union(row.visuals.mesh_bounds);
        bounds = bounds.union(row.rect);
    }
    galley.rect = Rect::from_min_max(Pos2::ZERO, bounds.max);
    result
}
