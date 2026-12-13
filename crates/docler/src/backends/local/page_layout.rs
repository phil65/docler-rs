//! Plain text that keeps a page's layout: columns line up as they do on the page.
//!
//! [`layout_text`] takes the characters of a page with their positions. It groups them into
//! words, lines and segments (words of a line with normal spaces between them), then gives
//! each segment a text column. Two rules keep tables readable: what is right of something on
//! the page, in any line, is right of it in the text; and what starts or ends where
//! a line near it does is aligned with it, so that the numbers of a column end in one place.

use std::collections::{BTreeMap, HashMap};

use pdf_oxide::text::bidi;

/// Gap between words, in font sizes.
const WORD_GAP: f32 = 0.12;
/// Gap between words with a space character between them, in font sizes.
const SPACE_GAP: f32 = 0.04;
/// Gap between words after a glyph whose width is estimated, in font sizes.
const ESTIMATED_WORD_GAP: f32 = 0.2;
/// Glyphs closer than this (in points) start at the same place.
const SAME_PLACE: f32 = 0.01;
/// Gap between segments, in font sizes: wider than the spaces of justified text.
const SEGMENT_GAP: f32 = 0.8;
/// A character drawn again this close to itself (in font sizes) is a fake bold or a shadow.
const DUPLICATE_OFFSET: f32 = 0.1;
/// Segments that start, or end, this close to each other (in font sizes) are aligned.
const ALIGNED: f32 = 0.1;
/// Spaces between segments of a line, at least.
const SEGMENT_SPACES: usize = 2;

/// A character on a page, in PDF coordinates (y grows upwards).
#[derive(Debug, Clone, Copy)]
pub(super) struct Glyph {
    pub ch: char,
    /// Origin: where the baseline of the character starts.
    pub x: f32,
    pub y: f32,
    /// Width of the character along its baseline, if known.
    pub width: Option<f32>,
    /// Distance to the next character's origin as the font and its spacing have it, if known.
    pub advance: Option<f32>,
    pub size: f32,
    /// Tells fonts apart.
    pub font: u32,
    /// Direction of the baseline in degrees, counter-clockwise (0: left to right).
    pub angle: f32,
}

/// A glyph in the frame of its own baseline: `u` along it, `v` up from it.
#[derive(Debug, Clone, Copy)]
struct Placed {
    glyph: Glyph,
    /// Position among the page's glyphs.
    index: usize,
    u: f32,
    v: f32,
}

#[derive(Debug, Clone)]
struct Word {
    chars: Vec<char>,
    /// Where each character starts.
    starts: Vec<f32>,
    end: f32,
    v: f32,
    size: f32,
    /// A space character stands before it.
    after_space: bool,
}

impl Word {
    fn start(&self) -> f32 {
        self.starts[0]
    }

    fn bottom(&self) -> f32 {
        self.v - 0.2 * self.size
    }

    fn top(&self) -> f32 {
        self.v + 0.75 * self.size
    }
}

/// Words of a line with normal spaces between them.
#[derive(Debug, Clone)]
struct Segment {
    line: usize,
    chars: Vec<char>,
    starts: Vec<f32>,
    end: f32,
    size: f32,
}

impl Segment {
    fn start(&self) -> f32 {
        self.starts[0]
    }

    /// Number of characters that start before `u`.
    fn chars_before(&self, u: f32) -> usize {
        self.starts.partition_point(|&start| start < u)
    }
}

/// The text of a page with its layout kept by spaces. Text in other directions than most of
/// the page's (a sideways note, a diagonal stamp) follows after it, laid out on its own.
pub(super) fn layout_text(glyphs: &[Glyph]) -> String {
    let mut by_angle: BTreeMap<i32, Vec<Placed>> = BTreeMap::new();
    for (index, glyph) in glyphs.iter().enumerate() {
        let finite = [glyph.x, glyph.y, glyph.size, glyph.angle]
            .iter()
            .all(|value| value.is_finite());
        if !finite || glyph.size <= 0.0 || glyph.ch.is_control() {
            continue;
        }
        // Whole degrees are enough to tell directions apart
        #[allow(clippy::cast_possible_truncation)]
        let angle = (glyph.angle.round() as i32).rem_euclid(360);
        let (sin, cos) = glyph.angle.to_radians().sin_cos();
        by_angle.entry(angle).or_default().push(Placed {
            glyph: *glyph,
            index,
            u: glyph.x * cos + glyph.y * sin,
            v: glyph.y * cos - glyph.x * sin,
        });
    }
    let mut groups: Vec<Vec<Placed>> = by_angle.into_values().collect();
    groups.sort_by_key(|group| std::cmp::Reverse(group.len())); // Stable: ties by angle
    let texts: Vec<String> = groups
        .into_iter()
        .map(lay_out)
        .filter(|text| !text.is_empty())
        .collect();
    texts.join("\n\n")
}

fn lay_out(glyphs: Vec<Placed>) -> String {
    let lines = lines(words(glyphs));
    let mut segments: Vec<Segment> = lines
        .iter()
        .enumerate()
        .flat_map(|(index, line)| segments(index, line))
        .collect();
    segments.sort_by(|a, b| a.start().total_cmp(&b.start()).then(a.line.cmp(&b.line)));
    let columns = columns(&segments, lines.len());

    let mut rows: Vec<Vec<char>> = vec![Vec::new(); lines.len()];
    for (segment, &column) in segments.iter().zip(&columns) {
        let row = &mut rows[segment.line];
        row.resize(column.max(row.len()), ' ');
        let text: String = segment.chars.iter().collect();
        if bidi::looks_rtl(&text) {
            row.extend(bidi::reorder_visual_to_logical(&text).chars());
        } else {
            row.extend(&segment.chars);
        }
    }

    let distances: Vec<f32> = lines
        .windows(2)
        .map(|pair| pair[0][0].v - pair[1][0].v)
        .collect();
    let mut sorted = distances.clone();
    sorted.sort_by(f32::total_cmp);
    let usual = sorted.get(sorted.len() / 2).copied().unwrap_or_default();

    let mut out = String::new();
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            let size = lines[index]
                .iter()
                .map(|word| word.size)
                .fold(0.0, f32::max);
            let distance = distances[index - 1];
            let apart = distance > 1.5 * usual && distance > 1.3 * size;
            out.push_str(if apart { "\n\n" } else { "\n" });
        }
        out.extend(row);
    }
    out
}

/// Group glyphs that stand next to each other on a baseline.
fn words(mut glyphs: Vec<Placed>) -> Vec<Word> {
    glyphs.sort_by(|a, b| b.v.total_cmp(&a.v));
    let mut baselines: Vec<&mut [Placed]> = Vec::new();
    let mut rest = glyphs.as_mut_slice();
    while let Some(first) = rest.first() {
        let (v, tolerance) = (first.v, 0.15 * first.glyph.size);
        let count = rest.partition_point(|glyph| v - glyph.v <= tolerance);
        let (baseline, below) = rest.split_at_mut(count);
        baseline.sort_by(|a, b| a.u.total_cmp(&b.u));
        for ligature in baseline.chunk_by_mut(|a, b| b.u - a.u < SAME_PLACE) {
            ligature.sort_by_key(|placed| placed.index);
        }
        baselines.push(baseline);
        rest = below;
    }
    estimate_widths(&mut baselines);
    let mut words = Vec::new();
    for baseline in baselines {
        words_of_baseline(baseline, &mut words);
    }
    words
}

/// Give glyphs without a width one: the distance a character usually has to the next one.
fn estimate_widths(baselines: &mut [&mut [Placed]]) {
    let mut distances: HashMap<(u32, char), Vec<f32>> = HashMap::new();
    for pair in baselines.iter().flat_map(|baseline| baseline.windows(2)) {
        let (glyph, distance) = (&pair[0].glyph, (pair[1].u - pair[0].u) / pair[0].glyph.size);
        if glyph.width.is_none() && distance >= DUPLICATE_OFFSET {
            // All digits of a font are equally wide, with few exceptions
            let ch = if glyph.ch.is_ascii_digit() {
                '0'
            } else {
                glyph.ch
            };
            distances
                .entry((glyph.font, ch))
                .or_default()
                .push(distance);
        }
    }
    let usual: HashMap<(u32, char), f32> = distances
        .into_iter()
        .map(|(key, mut distances)| {
            // Larger ones are gaps after a word, smaller ones narrowly set pairs
            distances.sort_by(f32::total_cmp);
            (key, distances[distances.len() / 4])
        })
        .collect();
    for baseline in baselines {
        let mut parts = 1.0; // Of a ligature: its letters all start where it starts
        for index in 0..baseline.len() {
            let same_place = index > 0 && baseline[index].u - baseline[index - 1].u < SAME_PLACE;
            parts = if same_place { parts + 1.0 } else { 1.0 };
            let glyph = &mut baseline[index].glyph;
            if glyph.width.is_none() {
                let ligature = if same_place { 0.28 * parts } else { 0.0 };
                let width = estimated_width(glyph, &usual).max(ligature);
                glyph.width = Some(width * glyph.size);
            }
        }
    }
}

/// Width of a glyph in font sizes, from the `usual` ones of its font's characters.
fn estimated_width(glyph: &Glyph, usual: &HashMap<(u32, char), f32>) -> f32 {
    // A character that only ends words would be as wide as the gap after them
    let widest = match glyph.ch {
        'm' | 'w' | 'M' | 'W' | '%' | '@' => 1.0,
        ch if ch.is_uppercase() => 0.8,
        ch if ch.is_ascii() => 0.6,
        _ => 1.0,
    };
    let ch = if glyph.ch.is_ascii_digit() {
        '0'
    } else {
        glyph.ch
    };
    usual
        .get(&(glyph.font, ch))
        .copied()
        .unwrap_or(widest)
        .min(widest)
}

fn words_of_baseline(glyphs: &[Placed], words: &mut Vec<Word>) {
    let mut current: Option<Word> = None;
    let mut previous: Option<&Placed> = None;
    let mut after_space = false;
    for placed in glyphs {
        let glyph = &placed.glyph;
        if glyph.ch.is_whitespace() {
            after_space = true;
            continue;
        }
        let repeated = previous.is_some_and(|before| {
            let distance = placed.u - before.u;
            let ligature = glyph.ch == 'f' && glyph.advance.is_none() && distance < SAME_PLACE;
            before.glyph.ch == glyph.ch && distance < DUPLICATE_OFFSET * glyph.size && !ligature
        });
        if repeated {
            continue;
        }
        let continues = previous.is_some_and(|before| {
            let widest = match (after_space, before.glyph.advance) {
                // Spaces can also be printed over text, as blank filling
                (true, Some(_)) => SPACE_GAP,
                (true, None) => return false,
                (false, Some(_)) => WORD_GAP,
                (false, None) => ESTIMATED_WORD_GAP,
            };
            let size = before.glyph.size.max(glyph.size);
            let width = before.glyph.width.unwrap_or(0.5 * size);
            // Letter spacing belongs to a word, unless it is as wide as a column gap
            let advance = before.glyph.advance.unwrap_or(width);
            let advance = advance.clamp(width, width + 0.35 * size);
            placed.u - (before.u + advance) <= widest * size
        });
        let end = placed.u + glyph.width.unwrap_or(0.5 * glyph.size);
        match &mut current {
            Some(word) if continues => {
                word.chars.push(glyph.ch);
                word.starts.push(placed.u);
                word.end = word.end.max(end);
                word.size = word.size.max(glyph.size);
            }
            _ => {
                words.extend(current.replace(Word {
                    chars: vec![glyph.ch],
                    starts: vec![placed.u],
                    end,
                    v: placed.v,
                    size: glyph.size,
                    after_space,
                }));
            }
        }
        after_space = false;
        previous = Some(placed);
    }
    words.extend(current);
}

/// Group words that stand side by side, from the top of the page to its bottom. The first
/// word of a line is its leftmost one.
fn lines(mut words: Vec<Word>) -> Vec<Vec<Word>> {
    // Long words first: they decide where lines are, raised or lowered bits join them
    words.sort_by(|a, b| (b.end - b.start()).total_cmp(&(a.end - a.start())));
    let mut lines: Vec<Vec<Word>> = Vec::new();
    for word in words {
        let found = lines.iter_mut().find(|line| on_line(&word, line));
        match found {
            Some(line) => line.push(word),
            None => lines.push(vec![word]),
        }
    }
    let baseline = |line: &[Word]| line[0].v;
    lines.sort_by(|a, b| baseline(b).total_cmp(&baseline(a)));
    for line in &mut lines {
        line.sort_by(|a, b| a.start().total_cmp(&b.start()));
    }
    lines
}

fn on_line(word: &Word, line: &[Word]) -> bool {
    let main = &line[0];
    if (word.v - main.v).abs() < 0.2 * word.size.min(main.size) {
        return true;
    }
    let overlap = word.top().min(main.top()) - word.bottom().max(main.bottom());
    let (height, main_height) = (word.top() - word.bottom(), main.top() - main.bottom());
    if overlap < 0.5 * height.min(main_height) {
        return false;
    }
    // Two small lines next to a tall one are not one line; a superscript touches its word
    overlap >= 0.6 * height.max(main_height)
        || line.iter().any(|other| {
            let gap = (word.start() - other.end).max(other.start() - word.end);
            gap < 0.3 * word.size.max(other.size)
        })
}

fn segments(index: usize, line: &[Word]) -> Vec<Segment> {
    let mut segments: Vec<Segment> = Vec::new();
    for word in line {
        if let Some(segment) = segments.last_mut() {
            let gap = word.start() - segment.end;
            let size = segment.size.max(word.size);
            if gap <= SEGMENT_GAP * size {
                // Also between overlapping words; a superscript touches its word
                if gap.abs() > WORD_GAP * size || word.after_space {
                    segment.chars.push(' ');
                    segment.starts.push(segment.end);
                }
                segment.chars.extend(&word.chars);
                segment.starts.extend(&word.starts);
                segment.end = segment.end.max(word.end);
                segment.size = size;
                continue;
            }
        }
        segments.push(Segment {
            line: index,
            chars: word.chars.clone(),
            starts: word.starts.clone(),
            end: word.end,
            size: word.size,
        });
    }
    segments
}

/// Text column of each of `segments`, which are sorted by where they start.
fn columns(segments: &[Segment], line_count: usize) -> Vec<usize> {
    let Some(left) = segments.first().map(Segment::start) else {
        return Vec::new();
    };
    let char_width = char_width(segments);
    let mut per_line = vec![0_usize; line_count];
    for segment in segments {
        per_line[segment.line] += 1;
    }
    let mut columns: Vec<usize> = Vec::with_capacity(segments.len());
    // Text that has a line for itself doesn't push others: a paragraph above a table, set in
    // a narrow font, would pull the table's columns apart
    let mut pushing: Vec<usize> = Vec::new();
    for (index, segment) in segments.iter().enumerate() {
        let start = segment.start();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let on_page = ((start - left) / char_width).round() as usize;
        let mut column = on_page;
        let mut free = 0; // First column after what is left of it in its line
        // With the start (first) or the end of the nearest line that has one there
        let mut aligned: Option<((usize, bool), usize)> = None;
        for &other_index in &pushing {
            let (other, other_column) = (&segments[other_index], columns[other_index]);
            let other_end = other_column + other.chars.len();
            if other.line == segment.line {
                free = free.max(other_end + SEGMENT_SPACES);
            } else if other.end <= start + 0.1 * char_width {
                let apart = start - other.end > WORD_GAP * segment.size;
                column = column.max(other_end + usize::from(apart));
            } else {
                let least = other.chars_before(start - 0.3 * char_width);
                column = column.max(other_column + least);
                let same = |a: f32, b: f32| (a - b).abs() < ALIGNED * segment.size;
                let same_start = same(other.start(), start);
                if !same_start && !same(other.end, segment.end) {
                    continue;
                }
                let nearness = (other.line.abs_diff(segment.line), !same_start);
                let other_aligned = if same_start {
                    Some(other_column)
                } else {
                    other_end.checked_sub(segment.chars.len())
                };
                if let Some(other_aligned) = other_aligned
                    && aligned.is_none_or(|(nearest, _)| nearness < nearest)
                {
                    aligned = Some((nearness, other_aligned));
                }
            }
        }
        let column = match aligned {
            Some((_, aligned)) if aligned >= free => aligned,
            _ => column.max(free),
        };
        columns.push(column);
        if per_line[segment.line] > 1 {
            pushing.push(index);
        }
    }
    columns
}

/// Width of most of the page's characters.
fn char_width(segments: &[Segment]) -> f32 {
    let mut widths: Vec<(f32, usize)> = segments
        .iter()
        .map(|segment| {
            let length = segment.chars.len();
            #[allow(clippy::cast_precision_loss)]
            let width = (segment.end - segment.start()) / length as f32;
            (width.max(0.1 * segment.size), length)
        })
        .collect();
    widths.sort_by(|a, b| a.0.total_cmp(&b.0));
    let half = widths.iter().map(|(_, length)| length).sum::<usize>() / 2;
    let mut seen = 0;
    for &(width, length) in &widths {
        seen += length;
        if seen > half {
            return width;
        }
    }
    1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` from `(x, y)` along `angle`, each character half a font size (10) wide.
    /// Vertical text has no widths, as from `pdf_oxide`.
    fn glyphs(text: &str, x: f32, y: f32, angle: f32) -> Vec<Glyph> {
        let (sin, cos) = angle.to_radians().sin_cos();
        let width = (cos.abs() > 0.2).then_some(5.0);
        #[allow(clippy::cast_precision_loss)]
        let at = |index: usize| index as f32 * 5.0;
        text.chars()
            .enumerate()
            .filter(|(_, ch)| *ch != ' ')
            .map(|(index, ch)| Glyph {
                ch,
                x: x + at(index) * cos,
                y: y + at(index) * sin,
                width,
                advance: width,
                size: 10.0,
                font: 0,
                angle,
            })
            .collect()
    }

    fn page(parts: &[(&str, f32, f32)]) -> String {
        let glyphs: Vec<Glyph> = parts
            .iter()
            .flat_map(|&(text, x, y)| glyphs(text, x, y, 0.0))
            .collect();
        layout_text(&glyphs)
    }

    #[test]
    fn nothing_gives_nothing() {
        assert_eq!(layout_text(&[]), "");
        let mut broken = glyphs("a", 0.0, 0.0, 0.0);
        broken[0].x = f32::NAN;
        assert_eq!(layout_text(&broken), "");
    }

    #[test]
    fn columns_line_up_with_empty_cells() {
        let text = page(&[
            ("name", 0.0, 100.0),
            ("in", 100.0, 100.0),
            ("out", 150.0, 100.0),
            ("a", 0.0, 88.0),
            ("7", 150.0, 88.0),
            ("b", 0.0, 76.0),
            ("5", 100.0, 76.0),
        ]);
        assert_eq!(
            text,
            "name                in        out\na                             7\nb                   5"
        );
    }

    #[test]
    fn right_aligned_numbers_stay_right_aligned() {
        // Set narrowly: what is left of the numbers needs more room than it has on the page
        let mut all = Vec::new();
        for (y, label, number) in [(100.0, "long label", "1234"), (88.0, "x", "5")] {
            let mut part = glyphs(label, 0.0, y, 0.0);
            for glyph in &mut part {
                glyph.x *= 0.5;
                (glyph.width, glyph.advance) = (Some(2.5), Some(2.5));
            }
            all.extend(part);
            #[allow(clippy::cast_precision_loss)]
            let start = 60.0 - 5.0 * number.len() as f32;
            all.extend(glyphs(number, start, y, 0.0));
        }
        let text = layout_text(&all);
        let lengths: Vec<usize> = text.lines().map(str::len).collect();
        assert_eq!(lengths[0], lengths[1], "{text}");
        assert!(text.starts_with("long label  "), "{text}");
    }

    #[test]
    fn the_same_start_counts_more_than_the_same_end() {
        // Both words end at 30, as set in a narrower type
        let mut all = glyphs("Parking", 0.0, 100.0, 0.0);
        for glyph in &mut all {
            glyph.x *= 6.0 / 7.0;
        }
        all.extend(glyphs("Smoker", 0.0, 88.0, 0.0));
        all.extend(glyphs("no", 100.0, 100.0, 0.0));
        all.extend(glyphs("yes", 100.0, 88.0, 0.0));
        let text = layout_text(&all);
        assert!(
            text.starts_with("Parking") && text.contains("\nSmoker"),
            "{text}"
        );
    }

    #[test]
    fn a_paragraph_does_not_spread_a_table() {
        let table = [("a", 0.0, 50.0), ("1", 50.0, 50.0)];
        let mut all: Vec<Glyph> = table
            .iter()
            .flat_map(|&(text, x, y)| glyphs(text, x, y, 0.0))
            .collect();
        let mut note = glyphs(&"word ".repeat(40), 0.0, 100.0, 0.0);
        for glyph in &mut note {
            glyph.x *= 0.4;
            glyph.size = 4.0;
            (glyph.width, glyph.advance) = (Some(2.0), Some(2.0));
        }
        let alone = layout_text(&all);
        all.extend(note);
        let row = layout_text(&all).lines().last().unwrap().to_owned();
        assert!(alone.len() <= row.len() && row.len() <= 30, "{row:?}");
    }

    #[test]
    fn superscripts_join_their_word_and_small_lines_stay_apart() {
        let mut all = glyphs("Loans", 0.0, 100.0, 0.0);
        let mut note = glyphs("1", 25.0, 103.5, 0.0);
        note[0].size = 6.0;
        all.extend(note);
        assert_eq!(layout_text(&all), "Loans1");

        let mut title = glyphs("Big", 0.0, 100.0, 0.0);
        for glyph in &mut title {
            glyph.size = 30.0;
            glyph.x *= 3.0;
            (glyph.width, glyph.advance) = (Some(15.0), Some(15.0));
        }
        title.extend(glyphs("one", 100.0, 112.0, 0.0));
        title.extend(glyphs("two", 100.0, 100.0, 0.0));
        assert_eq!(layout_text(&title).lines().count(), 2);
    }

    #[test]
    fn repeated_glyphs_are_a_fake_bold() {
        let mut all = glyphs("bold", 0.0, 0.0, 0.0);
        all.extend(glyphs("bold", 0.3, 0.0, 0.0));
        assert_eq!(layout_text(&all), "bold");
        assert_eq!(page(&[("all", 0.0, 0.0)]), "all");
    }

    #[test]
    fn a_space_only_counts_where_there_is_room_for_it() {
        let mut all = glyphs("total", 0.0, 0.0, 0.0);
        let blank = glyphs("x", 12.0, 0.0, 0.0)[0];
        all.push(Glyph { ch: ' ', ..blank });
        assert_eq!(layout_text(&all), "total");
    }

    #[test]
    fn sideways_text_is_laid_out_like_upright_text() {
        // The same table, going up the page
        let cells = [
            ("name of it", 0.0, 100.0),
            ("in", 100.0, 100.0),
            ("a", 0.0, 88.0),
            ("7", 100.0, 88.0),
        ];
        let sideways: Vec<Glyph> = cells
            .iter()
            .flat_map(|&(text, x, y)| glyphs(text, -y, x, 90.0))
            .collect();
        assert_eq!(layout_text(&sideways), page(&cells));
    }

    #[test]
    fn ligatures_of_sideways_text_stay_whole() {
        // Their letters start at the same place, the next one follows after the whole width
        let mut all = Vec::new();
        let mut y = 0.0;
        for part in [
            "i", "n", "fl", "a", "t", "i", "o", "n", " ", "o", "f", " ", "o", "ffi", "c", "e",
        ] {
            for ch in part.chars().filter(|ch| *ch != ' ') {
                all.extend(glyphs(&ch.to_string(), 0.0, y, 90.0));
            }
            y += match part.len() {
                1 => 5.0,
                parts => {
                    if parts == 2 {
                        5.6
                    } else {
                        8.4
                    }
                }
            };
        }
        assert_eq!(layout_text(&all), "inflation of office");
    }

    #[test]
    fn other_directions_follow_the_page() {
        let mut all = glyphs("a line of the page", 0.0, 100.0, 0.0);
        all.extend(glyphs("DRAFT", 0.0, 0.0, 45.0));
        assert_eq!(layout_text(&all), "a line of the page\n\nDRAFT");
    }

    #[test]
    fn right_to_left_text_is_in_reading_order() {
        // As painted, from left to right
        let text = page(&[("םולש", 0.0, 0.0), ("12", 60.0, 0.0)]);
        assert!(text.starts_with("שלום") && text.ends_with("12"), "{text}");
    }
}
