//! ilha_letra.rs: animated word-synced and line-synced lyrics view for the Dynamic Island.
//! Draws vertical edge fade, staggered per-line scroll springs, per-word sweep/glow/lift,
//! breathing intro/break dots, and click-to-seek hit rects.
use comum::windows::core::Interface;
use comum::windows::Win32::Graphics::Direct2D::Common::*;
use comum::windows::Win32::Graphics::Direct2D::*;
use comum::windows::Win32::Graphics::DirectWrite::*;
use comum::*;

use crate::letra::{DadosLetra, EstadoLetra};
use crate::{anim, ui};

#[derive(Clone)]
struct VisWord {
    s: String,
    t0: f64,
    t1: f64,
    x: f32, // relative to row left
    w: f32,
    lift: Spring1D,
    scale: Spring1D,
    glow: f32,
}

#[derive(Clone)]
struct VisRow {
    text: String,
    words: Vec<VisWord>,
    w: f32,
}

#[derive(Clone)]
struct VisLine {
    t: f64,
    t_fim: f64,
    rows: Vec<VisRow>,
    y_center: f32,
    height: f32,
    word_synced: bool,
    // Per-line springs for staggered scroll cascade
    scroll_spr: Spring1D,
    scale_spr: Spring1D,
    focus: f32,
}

#[derive(Clone, Copy, Default)]
struct Spring1D {
    x: f32,
    v: f32,
    t: f32,
}

impl Spring1D {
    fn new(val: f32) -> Self {
        Self { x: val, v: 0.0, t: val }
    }
    fn step(&mut self, dt_ms: f32, response: f32, damping: f32) {
        let wn = 6.283_185_3 / response.max(0.08);
        let k = wn * wn;
        let c = 4.0 * std::f32::consts::PI * damping / response.max(0.08);
        let mut left = (dt_ms / 1000.0).min(0.06);
        while left > 0.0 {
            let h = left.min(0.002);
            self.v += (-k * (self.x - self.t) - c * self.v) * h;
            self.x += self.v * h;
            left -= h;
        }
        if (self.x - self.t).abs() < 0.02 && self.v.abs() < 0.25 {
            self.x = self.t;
            self.v = 0.0;
        }
    }
}

struct RendererState {
    dados: DadosLetra,
    cache_gen: u64,
    cache_w: i32,
    cache_fs: i32,
    tf_main: Option<IDWriteTextFormat>,
    tf_sub: Option<IDWriteTextFormat>,
    lines: Vec<VisLine>,
    scroll_init: bool,
    last_frame_ms: f64,
    last_pos: f64,
    /// Click targets for visible lines: (rect, target_time_seconds)
    hit_lines: Vec<(RectF, f64)>,
}

impl Default for RendererState {
    fn default() -> Self {
        Self {
            dados: DadosLetra::default(),
            cache_gen: u64::MAX,
            cache_w: 0,
            cache_fs: 0,
            tf_main: None,
            tf_sub: None,
            lines: Vec::new(),
            scroll_init: false,
            last_frame_ms: 0.0,
            last_pos: 0.0,
            hit_lines: Vec::new(),
        }
    }
}

static RS: Global<Option<RendererState>> = Global::new(None);
fn rs() -> &'static mut RendererState {
    RS.get().get_or_insert_with(RendererState::default)
}

pub fn tempo_linha_hit(idx: usize) -> Option<f64> {
    rs().hit_lines.get(idx).map(|x| x.1)
}

pub fn hits_visiveis() -> Vec<(RectF, usize)> {
    rs().hit_lines.iter().enumerate().map(|(i, (r, _))| (*r, i)).collect()
}

fn ensure_formats(st: &mut RendererState, fs: f32) {
    let fs_key = (fs * 10.0).round() as i32;
    if st.cache_fs != fs_key || st.tf_main.is_none() {
        let tf = ui::format(fs, DWRITE_FONT_WEIGHT_BOLD, false, DWRITE_TEXT_ALIGNMENT_LEADING);
        unsafe {
            let _ = tf.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = tf.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }
        let tf_sub = ui::format((fs - 3.0).max(11.0), DWRITE_FONT_WEIGHT_SEMI_BOLD, false, DWRITE_TEXT_ALIGNMENT_CENTER);
        unsafe {
            let _ = tf_sub.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = tf_sub.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }
        st.tf_main = Some(tf);
        st.tf_sub = Some(tf_sub);
        st.cache_fs = fs_key;
        st.cache_w = 0;
    }
}

fn measure(tf: &IDWriteTextFormat, s: &str) -> f32 {
    if s.is_empty() {
        return 0.0;
    }
    let w16 = w(s);
    unsafe {
        if let Ok(lay) = ui::dw().CreateTextLayout(&w16, tf, 4000.0, 120.0) {
            let mut m = DWRITE_TEXT_METRICS::default();
            if lay.GetMetrics(&mut m).is_ok() {
                return m.widthIncludingTrailingWhitespace.max(m.width);
            }
        }
    }
    ui::text_width(tf, s)
}

fn rebuild_layout(st: &mut RendererState, max_w: f32, fs: f32, max_rows: usize) {
    let tf = st.tf_main.as_ref().unwrap().clone();
    let row_h = (fs * 1.26).round();
    let line_gap = (fs * 0.74).round();
    let space_w = measure(&tf, " ").max(fs * 0.25);

    let mut vis: Vec<VisLine> = Vec::with_capacity(st.dados.linhas.len());
    let mut y = 0.0f32;

    for ln in &st.dados.linhas {
        let mut rows: Vec<VisRow> = Vec::new();
        let has_words = st.dados.word_synced && !ln.palavras.is_empty();

        if has_words {
            // Group sub-word syllables (tokens without trailing space) so wrapping never splits a word mid-syllable
            let mut groups: Vec<&[crate::letra::Palavra]> = Vec::new();
            let mut g_start = 0usize;
            for (idx, pw) in ln.palavras.iter().enumerate() {
                let ends_word = pw.s.ends_with(|c: char| c.is_whitespace()) || idx + 1 == ln.palavras.len();
                if ends_word {
                    groups.push(&ln.palavras[g_start..=idx]);
                    g_start = idx + 1;
                }
            }
            let mut cur_words: Vec<VisWord> = Vec::new();
            let mut cur_w = 0.0f32;
            for grp in groups {
                let grp_w: f32 = grp.iter().map(|pw| measure(&tf, &pw.s)).sum();
                if !cur_words.is_empty() && cur_w + grp_w > max_w && rows.len() + 1 < max_rows {
                    let row_text: String = cur_words.iter().map(|x| x.s.as_str()).collect();
                    let vis_w = measure(&tf, row_text.trim_end());
                    rows.push(VisRow { text: row_text, words: cur_words, w: vis_w.min(max_w) });
                    cur_words = Vec::new();
                    cur_w = 0.0;
                }
                for pw in grp {
                    let ww = measure(&tf, &pw.s);
                    cur_words.push(VisWord {
                        s: pw.s.clone(),
                        t0: pw.t0,
                        t1: pw.t1.max(pw.t0 + 0.06),
                        x: cur_w,
                        w: ww,
                        lift: Spring1D::new(0.0),
                        scale: Spring1D::new(1.0),
                        glow: 0.0,
                    });
                    cur_w += ww;
                }
            }
            if !cur_words.is_empty() {
                let row_text: String = cur_words.iter().map(|x| x.s.as_str()).collect();
                let vis_w = measure(&tf, row_text.trim_end());
                rows.push(VisRow { text: row_text, words: cur_words, w: vis_w.min(max_w) });
            }
        } else {
            let mut cur_text = String::new();
            let mut cur_w = 0.0f32;
            for tok in ln.s.split_whitespace() {
                let tw = measure(&tf, tok);
                let add_w = if cur_text.is_empty() { tw } else { space_w + tw };
                if !cur_text.is_empty() && cur_w + add_w > max_w && rows.len() + 1 < max_rows {
                    rows.push(VisRow { text: cur_text, words: Vec::new(), w: cur_w.min(max_w) });
                    cur_text = tok.to_string();
                    cur_w = tw;
                } else {
                    if !cur_text.is_empty() {
                        cur_text.push(' ');
                    }
                    cur_text.push_str(tok);
                    cur_w += add_w;
                }
            }
            if !cur_text.is_empty() {
                rows.push(VisRow { text: cur_text, words: Vec::new(), w: cur_w.min(max_w) });
            }
        }

        if rows.is_empty() {
            continue;
        }
        let h = rows.len() as f32 * row_h;
        let y_center = y + h * 0.5;
        y += h + line_gap;
        vis.push(VisLine {
            t: ln.t,
            t_fim: ln.t_fim,
            rows,
            y_center,
            height: h,
            word_synced: has_words,
            scroll_spr: Spring1D::new(0.0),
            scale_spr: Spring1D::new(0.85),
            focus: 0.0,
        });
    }

    st.lines = vis;
    st.scroll_init = false;
    st.cache_gen = st.dados.gen;
    st.cache_w = max_w.round() as i32;
}

unsafe fn make_grad(dc: &ID2D1DeviceContext, p0: Ponto, p1: Ponto, stops: &[(f32, Cor)]) -> Option<ID2D1LinearGradientBrush> {
    let gs_stops: Vec<D2D1_GRADIENT_STOP> = stops.iter().map(|&(position, color)| D2D1_GRADIENT_STOP { position, color }).collect();
    let rt: ID2D1RenderTarget = dc.cast().ok()?;
    let gsc = rt.CreateGradientStopCollection(&gs_stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP).ok()?;
    rt.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: p0, endPoint: p1 }, None, &gsc).ok()
}

unsafe fn soft_glow(dc: &ID2D1DeviceContext, c: Ponto, rx: f32, ry: f32, cor: Cor) {
    if cor.a <= 0.003 || rx <= 0.5 || ry <= 0.5 {
        return;
    }
    let stops = [
        D2D1_GRADIENT_STOP { position: 0.0, color: cor },
        D2D1_GRADIENT_STOP { position: 0.50, color: col(cor.r, cor.g, cor.b, cor.a * 0.35) },
        D2D1_GRADIENT_STOP { position: 1.0, color: col(cor.r, cor.g, cor.b, 0.0) },
    ];
    let Ok(rt) = dc.cast::<ID2D1RenderTarget>() else { return };
    let Ok(gsc) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
    let Ok(rb) = rt.CreateRadialGradientBrush(
        &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
            center: c,
            gradientOriginOffset: pt(0.0, 0.0),
            radiusX: rx,
            radiusY: ry,
        },
        None,
        &gsc,
    ) else {
        return;
    };
    dc.FillEllipse(&ell(c, rx, ry), &rb);
}

/// Subtle, minimal breathing wave dots (used for loading and cleanly tucked above upcoming lines during breaks)
unsafe fn draw_subtle_wave(dc: &ID2D1DeviceContext, br: &ID2D1SolidColorBrush, cx: f32, cy: f32, alpha: f32, cor_texto: Cor, radius: f32, now_s: f64) {
    if alpha <= 0.02 {
        return;
    }
    let gap = radius * 3.4;
    let x0 = cx - gap;
    for i in 0..3 {
        let phase = (now_s * 2.8 - i as f64 * 0.55).sin() as f32;
        let k = phase * 0.5 + 0.5;
        let op = (0.20 + 0.42 * k) * alpha;
        let dy = -radius * 0.55 * (k - 0.5);
        let r = radius * (0.88 + 0.16 * k);
        br.SetColor(&col(cor_texto.r, cor_texto.g, cor_texto.b, op.clamp(0.0, 1.0)));
        dc.FillEllipse(&ell(pt(x0 + i as f32 * gap, cy + dy), r, r), br);
    }
}

pub unsafe fn draw(
    dc: &ID2D1DeviceContext,
    br: &ID2D1SolidColorBrush,
    rect: RectF,
    pos: f64,
    tint: Cor,
    grande: bool,
    cor_texto: Cor,
) {
    let st = rs();
    st.hit_lines.clear();

    if let Some(d) = crate::letra::snapshot_se_mudou(st.dados.gen) {
        st.dados = d;
    }

    let now_ms = anim::now();
    let dt_ms = if st.last_frame_ms > 0.0 {
        ((now_ms - st.last_frame_ms) as f32).clamp(1.0, 60.0)
    } else {
        16.0
    };
    st.last_frame_ms = now_ms;

    let vw = (rect.right - rect.left).max(40.0);
    let vh = (rect.bottom - rect.top).max(16.0);
    let cx = (rect.left + rect.right) * 0.5;
    let cy = (rect.top + rect.bottom) * 0.5;

    let fs = if grande { 19.5 } else { 15.5 };
    ensure_formats(st, fs);

    let (tr_, tg_, tb_) = (cor_texto.r, cor_texto.g, cor_texto.b);
    match st.dados.estado {
        EstadoLetra::Carregando => {
            draw_subtle_wave(dc, br, cx, cy, 0.85, cor_texto, if grande { 2.8 } else { 2.2 }, now_ms / 1000.0);
            return;
        }
        EstadoLetra::Instrumental => {
            if let Some(tf) = &st.tf_sub {
                br.SetColor(&col(tr_, tg_, tb_, 0.38));
                dc.DrawText(&w(&comum::tr_pick("♪ Instrumental", "♪ Instrumental")), tf, &rect, br, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
            }
            return;
        }
        EstadoLetra::SemLetra | EstadoLetra::Ocioso => {
            if st.dados.linhas.is_empty() {
                if let Some(tf) = &st.tf_sub {
                    br.SetColor(&col(tr_, tg_, tb_, 0.34));
                    dc.DrawText(&w(&comum::tr_pick("Sem letra disponível", "No lyrics available")), tf, &rect, br, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
                }
                return;
            }
        }
        EstadoLetra::Pronto => {}
    }

    let pad_x = if grande { 16.0 } else { 12.0 };
    let max_w = (vw - pad_x * 2.0).max(80.0);
    let max_rows = if grande { 3 } else { 2 };

    if st.cache_gen != st.dados.gen || (st.cache_w - max_w.round() as i32).abs() > 2 {
        rebuild_layout(st, max_w, fs, max_rows);
    }
    if st.lines.is_empty() {
        return;
    }

    // Compensate gently for Windows audio output latency (-40 ms) so words hit right on the beat!
    let t_now = (pos - 0.04).max(0.0);

    // Determine active line & quiet instrumental gaps
    let next_idx = st.lines.partition_point(|l| l.t <= t_now);
    let active_idx: Option<usize>;
    let mut in_break = false;
    let mut break_env = 0.0f32;

    if next_idx == 0 {
        let first_t = st.lines[0].t;
        if first_t >= 2.8 && t_now < first_t - 0.25 {
            active_idx = None;
            in_break = true;
            break_env = (((first_t - 0.25) - t_now) / 0.45).clamp(0.0, 1.0) as f32;
        } else {
            active_idx = Some(0);
        }
    } else {
        let prev = &st.lines[next_idx - 1];
        if let Some(nxt) = st.lines.get(next_idx) {
            let gap = nxt.t - prev.t_fim;
            if gap >= 4.5 && t_now > prev.t_fim + 0.55 && t_now < nxt.t - 0.25 {
                active_idx = None;
                in_break = true;
                let ein = ((t_now - (prev.t_fim + 0.55)) / 0.45).clamp(0.0, 1.0) as f32;
                let eout = (((nxt.t - 0.25) - t_now) / 0.40).clamp(0.0, 1.0) as f32;
                break_env = ein.min(eout);
            } else {
                active_idx = Some(next_idx - 1);
            }
        } else {
            active_idx = Some(next_idx - 1);
        }
    }

    let focus_anchor = active_idx.unwrap_or_else(|| next_idx.min(st.lines.len().saturating_sub(1)));
    let target_scroll = if active_idx.is_some() {
        st.lines[focus_anchor].y_center
    } else {
        // During an intro/break, let the upcoming line sit gently just below center
        st.lines[focus_anchor].y_center - fs * 0.55
    };

    let big_jump = (pos - st.last_pos).abs() > 8.0;
    st.last_pos = pos;

    // Update per-line staggered scroll and scale springs
    let k_foc = 1.0 - (-dt_ms / 140.0).exp();
    for (i, ln) in st.lines.iter_mut().enumerate() {
        let dist = (i as isize - focus_anchor as isize).unsigned_abs().min(5);
        let is_act = active_idx == Some(i);

        let tgt_scale = if is_act {
            1.02
        } else if dist == 1 {
            0.85
        } else {
            0.76
        };
        let tgt_foc = if is_act { 1.0 } else { 0.0 };

        if !st.scroll_init || big_jump {
            ln.scroll_spr = Spring1D::new(target_scroll);
            ln.scale_spr = Spring1D::new(tgt_scale);
            ln.focus = tgt_foc;
        } else {
            ln.scroll_spr.t = target_scroll;
            // Staggered spring response: active line leads smoothly, neighbors trail organically!
            let resp = 0.38 + dist as f32 * 0.068;
            let damp = (0.80 - dist as f32 * 0.015).max(0.70);
            ln.scroll_spr.step(dt_ms, resp, damp);

            ln.scale_spr.t = tgt_scale;
            ln.scale_spr.step(dt_ms, 0.36, 0.72);

            ln.focus += (tgt_foc - ln.focus) * k_foc;
            if (ln.focus - tgt_foc).abs() < 0.002 {
                ln.focus = tgt_foc;
            }
        }
    }
    st.scroll_init = true;

    // Subtle atmospheric album-art background glow woven behind the lyrics
    let breathe = 0.85 + 0.15 * ((now_ms / 1000.0 * 1.4).sin() as f32);
    soft_glow(
        dc,
        pt(cx, cy),
        vw * 0.46,
        vh * 0.44,
        col(tint.r, tint.g, tint.b, (if grande { 0.16 } else { 0.13 }) * breathe),
    );

    // Vertical edge fade mask so lines blend into the glass background
    let mask_grad = make_grad(
        dc,
        pt(0.0, rect.top),
        pt(0.0, rect.bottom),
        &[
            (0.00, col(1.0, 1.0, 1.0, 0.0)),
            (0.28, col(1.0, 1.0, 1.0, 1.0)),
            (0.72, col(1.0, 1.0, 1.0, 1.0)),
            (1.00, col(1.0, 1.0, 1.0, 0.0)),
        ],
    );
    let lp = D2D1_LAYER_PARAMETERS1 {
        contentBounds: rect,
        geometricMask: std::mem::ManuallyDrop::new(None),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: mat::ident(),
        opacity: 1.0,
        opacityBrush: std::mem::ManuallyDrop::new(mask_grad.and_then(|g| g.cast().ok())),
        layerOptions: D2D1_LAYER_OPTIONS1_NONE,
    };
    dc.PushLayer(&lp, None);

    let tf = st.tf_main.as_ref().unwrap().clone();
    let row_h = (fs * 1.26).round();
    let fade_w = (fs * 0.85).max(10.0);

    // Minimal, understated breathing dots cleanly tucked above the upcoming line during long breaks
    if in_break && break_env > 0.02 {
        let up_ln = &st.lines[focus_anchor];
        let up_top = cy + (up_ln.y_center - up_ln.scroll_spr.x) - up_ln.height * 0.5;
        let dot_y = (up_top - fs * 0.85).clamp(rect.top + vh * 0.24, cy - 4.0);
        draw_subtle_wave(dc, br, cx, dot_y, break_env * 0.85, cor_texto, if grande { 2.4 } else { 2.0 }, now_ms / 1000.0);
    }

    let mut old_xf = Default::default();
    dc.GetTransform(&mut old_xf);

    let k_glow = 1.0 - (-dt_ms / 95.0).exp();

    for (i, ln) in st.lines.iter_mut().enumerate() {
        let screen_yc = cy + (ln.y_center - ln.scroll_spr.x);
        if screen_yc + ln.height * 0.7 < rect.top - 12.0 || screen_yc - ln.height * 0.7 > rect.bottom + 12.0 {
            continue;
        }

        let foc = ln.focus;
        let is_active = active_idx == Some(i);
        let dist = (i as isize - focus_anchor as isize).unsigned_abs();
        let is_past = match active_idx {
            Some(ai) => i < ai,
            None => i < next_idx,
        };

        // Click-to-seek hit rect
        let line_top = screen_yc - ln.height * 0.5;
        let hit_r = rf(
            rect.left + pad_x,
            line_top.max(rect.top),
            rect.right - pad_x,
            (line_top + ln.height).min(rect.bottom),
        );
        if hit_r.bottom > hit_r.top + 4.0 {
            st.hit_lines.push((hit_r, ln.t));
        }

        // Background-recessed opacity & scale: keeps inactive lyrics soft & dreamy in the background
        let line_scale = ln.scale_spr.x;
        let idle_alpha = if dist <= 1 {
            if is_past { 0.19 } else { 0.25 }
        } else {
            0.09
        };
        let active_max = 0.90; // refined luminous off-white (blends naturally into dark glass!)
        let base_alpha = idle_alpha + (active_max - idle_alpha) * foc;

        // Subtle gentle float on the active line
        let line_float = -2.2 * foc;

        if ln.word_synced && (is_active || foc > 0.12) {
            // Word-synced rendering with per-word sweep, lift, and glow springs
            for (ri, row) in ln.rows.iter_mut().enumerate() {
                let ry_c = line_top + (ri as f32 + 0.5) * row_h;
                let row_left = cx - row.w * 0.5;

                for wd in &mut row.words {
                    let wx0 = row_left + wd.x;
                    let wx1 = wx0 + wd.w;
                    let wcx = (wx0 + wx1) * 0.5;

                    let w_dur = (wd.t1 - wd.t0).max(0.06);
                    let (prog, tgt_lift, tgt_wscale, tgt_glow) = if t_now < wd.t0 {
                        (0.0f32, 0.0f32, 1.0f32, 0.0f32)
                    } else if t_now <= wd.t1 {
                        let p = ((t_now - wd.t0) / w_dur).clamp(0.0, 1.0) as f32;
                        let arch = (p * std::f32::consts::PI).sin();
                        let lift = -fs * 0.13 * arch;
                        let swell = 1.0 + 0.055 * arch;
                        let glow = if p < 0.15 {
                            p / 0.15
                        } else if p < 0.60 {
                            1.0
                        } else {
                            ((1.0 - p) / 0.40).clamp(0.0, 1.0)
                        };
                        (p, lift, swell, glow)
                    } else {
                        // Already sung: stays lit cleanly without lingering glow or lift
                        (1.0f32, 0.0f32, 1.0f32, 0.0f32)
                    };

                    // True damped spring physics per word (smooth bounce & settle!)
                    wd.lift.t = tgt_lift * foc;
                    wd.lift.step(dt_ms, 0.30, 0.62);
                    wd.scale.t = 1.0 + (tgt_wscale - 1.0) * foc;
                    wd.scale.step(dt_ms, 0.34, 0.66);
                    wd.glow += (tgt_glow * foc - wd.glow) * k_glow;

                    let total_scale = line_scale * wd.scale.x;
                    let wy_c = screen_yc + (ry_c - screen_yc) * line_scale + line_float + wd.lift.x;

                    // CRITICAL: draw_r.left == wx0 (exact match with gradient origin, zero stray lit first letters!)
                    let draw_r = rf(wx0, wy_c - row_h * 0.56, wx1 + 6.0, wy_c + row_h * 0.56);

                    if wd.glow > 0.08 {
                        soft_glow(
                            dc,
                            pt(wcx, wy_c),
                            (wd.w * 0.65).max(14.0),
                            fs * 0.82,
                            col(tint.r * 0.32 + 0.68, tint.g * 0.32 + 0.68, tint.b * 0.32 + 0.68, 0.20 * wd.glow),
                        );
                    }

                    let xf = mat::mul(&mat::scale(total_scale, total_scale, wcx, wy_c), &old_xf);
                    dc.SetTransform(&xf);
                    let w16 = w(&wd.s);

                    let dim_a = (0.30 * foc + idle_alpha * (1.0 - foc)).clamp(0.0, 1.0);
                    let lit_a = (active_max * foc + idle_alpha * (1.0 - foc)).clamp(0.0, 1.0);

                    if prog <= 0.001 {
                        // Unsung: pure solid dim brush -> mathematically impossible for first letters to glow early!
                        br.SetColor(&col(tr_, tg_, tb_, dim_a));
                        dc.DrawText(&w16, &tf, &draw_r, br, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                    } else if prog >= 0.999 {
                        br.SetColor(&col(tr_, tg_, tb_, lit_a));
                        dc.DrawText(&w16, &tf, &draw_r, br, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                    } else {
                        // Exact Bloom sweep: at prog=0 -> g1 == wx0 (100% dim); at prog=1 -> g0 == wx0+wd.w (100% lit)!
                        let fw = fade_w.min((wd.w * 0.65).max(4.0));
                        let g0 = wx0 - fw + prog * (wd.w + fw);
                        let g1 = g0 + fw;
                        if let Some(gb) = make_grad(
                            dc,
                            pt(g0, wy_c),
                            pt(g1, wy_c),
                            &[(0.0, col(tr_, tg_, tb_, lit_a)), (1.0, col(tr_, tg_, tb_, dim_a))],
                        ) {
                            dc.DrawText(&w16, &tf, &draw_r, &gb, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                        } else {
                            br.SetColor(&col(tr_, tg_, tb_, lit_a));
                            dc.DrawText(&w16, &tf, &draw_r, br, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                        }
                    }
                    dc.SetTransform(&old_xf);
                }
            }
        } else {
            // Line-synced and background lines: whole-line highlight without per-word sweep
            let xf = mat::mul(&mat::scale(line_scale, line_scale, cx, screen_yc + line_float), &old_xf);
            dc.SetTransform(&xf);

            // Subtle breathing on the next line during instrumental breaks
            let break_boost = if in_break && i == focus_anchor {
                0.05 * ((now_ms / 1000.0 * 2.2).sin() as f32)
            } else {
                0.0
            };

            for (ri, row) in ln.rows.iter().enumerate() {
                let ry_c = line_top + (ri as f32 + 0.5) * row_h + line_float;
                let row_left = cx - row.w * 0.5;
                let draw_r = rf(row_left, ry_c - row_h * 0.56, row_left + row.w + 6.0, ry_c + row_h * 0.56);
                let w16 = w(&row.text);

                if foc > 0.15 {
                    soft_glow(
                        dc,
                        pt(cx, ry_c),
                        (row.w * 0.54).max(26.0),
                        fs * 0.92,
                        col(tint.r * 0.30 + 0.70, tint.g * 0.30 + 0.70, tint.b * 0.30 + 0.70, 0.18 * foc),
                    );
                }
                br.SetColor(&col(tr_, tg_, tb_, (base_alpha + break_boost).clamp(0.0, 1.0)));
                dc.DrawText(&w16, &tf, &draw_r, br, D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
            }
            dc.SetTransform(&old_xf);
        }
    }

    dc.PopLayer();
}
