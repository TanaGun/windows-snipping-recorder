//! Stitching of the frames of a scrolling capture. Pure functions: no Windows calls.
//!
//! A frame is `width * height * 4` bytes, top down. The content moves up by `shift` rows
//! between two frames: row `y` of the new frame shows row `y + shift` of the old one.
//! Each step keeps the stitched rows above a seam and takes everything below it from the new
//! frame. The seam is as low as the frames allow, and above anything that floats over the lower
//! part of the area, so that such a thing ends up once, at the end of the picture.

/// Width in pixels of the cells that rows are compared in.
const CELL: usize = 16;
/// Cells at the right edge where a scrollbar moves beside otherwise still or moving rows.
const SCROLLBAR_CELLS: usize = 3;
/// Fewer matching cells with detail than this is no evidence at all.
const MIN_EVIDENCE: u32 = 8;
/// Share of differing cells up to which a shift counts as an exact match.
const EXACT: f64 = 0.01;
/// Shifts this close to each other can belong to one movement in which some content moved a
/// little differently, such as a page that reflows while it scrolls.
const NEIGHBOURS: usize = 8;
/// The rows next to the seam that must confirm a shift: at least this many rows, and more
/// until they hold this many cells with detail.
const SEAM_ROWS: usize = 24;
const SEAM_DETAIL: u32 = 64;
/// A shift that explains only part of the area: the largest share of differing cells (bars and
/// boxes over a real page were measured to leave up to 0.72 differing), the
/// smallest share for any unrelated shift, and how far apart the two must be.
const PARTIAL: f64 = 0.8;
const UNRELATED: f64 = 0.6;
const MARGIN: f64 = 0.2;
/// Matching cells with detail that such a shift needs.
const PLENTY: u32 = 8 * MIN_EVIDENCE;
/// A row of pixels with this many changes of colour at most is blank or a rule line. Scroll
/// rounding can move such a row by a pixel against its neighbours.
const PLAIN_CHANGES: usize = 6;
/// Changed cells that one other distance must explain to count as content that moved
/// differently, rather than content that changed.
const MOVED_APART: u32 = 4 * MIN_EVIDENCE;
/// Columns that scroll side by side can be rounded this many rows apart.
const NUDGE: usize = 2;

#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// The content moved up by `shift` rows. `guessed` means that the content repeats and
    /// only the expected distance decided between several possible shifts.
    Moved { shift: u32, guessed: bool },
    /// The content did not move.
    Unchanged,
    /// No reliable shift; nothing was added.
    NoMatch,
    /// The height limit is reached; the result is complete up to the limit.
    Full,
}

/// Hashes of the cells of one frame.
struct Signature {
    cells: Vec<u64>,
    /// Whether a cell differs from the one above it. Only those can show a vertical shift.
    detail: Vec<bool>,
    /// Whether a cell holds more than one colour.
    textured: Vec<bool>,
    /// Per row: whether it is blank or a rule line.
    plain: Vec<bool>,
}

/// The chosen shift.
struct Found {
    shift: usize,
    footer: usize,
    ratio: f64,
    /// Only the wheel distance decided between equally good shifts.
    guessed: bool,
    /// Part of the area moved differently.
    partial: bool,
}

impl Found {
    fn new(candidate: Candidate, guessed: bool, partial: bool) -> Self {
        Self {
            shift: candidate.shift,
            footer: candidate.footer,
            ratio: candidate.ratio,
            guessed,
            partial,
        }
    }
}

struct Frame {
    pixels: Vec<u8>,
    signature: Signature,
}

pub struct Stitcher {
    width: usize,
    height: usize,
    /// Cells per row.
    columns: usize,
    max_rows: usize,
    output: Vec<u8>,
    last: Frame,
    /// Rows of the area that scroll and that nothing floats over.
    body: usize,
}

/// What stays in place between two frames.
struct Fixed {
    /// Columns that are the same in both frames, such as a fixed sidebar or plain margins.
    still: Vec<bool>,
    /// Rows at the top and bottom that are the same in both frames.
    top: usize,
    bottom: usize,
    /// The part of those rows that has detail, so it is certainly a header or footer.
    sure_top: usize,
    sure_bottom: usize,
}

#[derive(Clone, Copy)]
struct Candidate {
    shift: usize,
    footer: usize,
    ratio: f64,
    evidence: u32,
    differing: u32,
    /// Differing cells at the right edge, which only break ties.
    edge_differing: u32,
}

impl Signature {
    fn new(pixels: &[u8], width: usize) -> Self {
        let mut cells = Vec::new();
        let mut textured = Vec::new();
        let mut plain = Vec::new();
        for row in pixels.chunks_exact(width * 4) {
            let changes = row
                .as_chunks::<4>()
                .0
                .windows(2)
                .filter(|pair| pair[0] != pair[1]);
            plain.push(changes.take(PLAIN_CHANGES + 1).count() <= PLAIN_CHANGES);
            for cell in row.chunks(CELL * 4) {
                let hash = cell.as_chunks::<4>().0.iter().fold(
                    0xcbf2_9ce4_8422_2325_u64,
                    |hash, pixel| {
                        (hash ^ u64::from(u32::from_le_bytes(*pixel)))
                            .wrapping_mul(0x0100_0000_01b3)
                    },
                );
                cells.push(hash);
                textured.push(
                    cell.as_chunks::<4>()
                        .0
                        .windows(2)
                        .any(|pair| pair[0] != pair[1]),
                );
            }
        }
        let columns = width.div_ceil(CELL);
        let detail = (0..cells.len())
            .map(|index| index >= columns && cells[index] != cells[index - columns])
            .collect();
        Self {
            cells,
            detail,
            textured,
            plain,
        }
    }
}

impl Stitcher {
    /// `first` must hold `width * height * 4` bytes. The result never exceeds `max_rows`.
    pub fn new(width: u32, height: u32, first: Vec<u8>, max_rows: u32) -> Self {
        let (width, height) = (width as usize, height as usize);
        assert!(width > 0 && height > 0 && first.len() == width * height * 4);
        Self {
            width,
            height,
            columns: width.div_ceil(CELL),
            max_rows: (max_rows as usize).max(height),
            output: first.clone(),
            last: Frame {
                signature: Signature::new(&first, width),
                pixels: first,
            },
            body: height,
        }
    }

    /// Rows of the area that scroll, as far as known.
    pub fn body_height(&self) -> u32 {
        self.body as u32
    }

    pub fn rows(&self) -> u32 {
        (self.output.len() / (self.width * 4)) as u32
    }

    /// The stitched image as width, height and pixels.
    pub fn finish(self) -> (u32, u32, Vec<u8>) {
        (self.width as u32, self.rows(), self.output)
    }

    /// Add the next frame. `expected` is the shift that the wheel distance predicts.
    pub fn push(&mut self, pixels: Vec<u8>, expected: Option<u32>) -> Step {
        assert_eq!(pixels.len(), self.last.pixels.len());
        let next = Frame {
            signature: Signature::new(&pixels, self.width),
            pixels,
        };
        let in_place = self.compare_in_place(&next.signature);
        if in_place.differing == 0 {
            self.last = next;
            return Step::Unchanged;
        }

        let fixed = self.fixed_parts(&next.signature);
        let found = self
            .best_shift(&next.signature, &fixed, expected)
            .filter(|found| found.ratio < in_place.ratio)
            .and_then(|found| self.place_seam(&next.signature, &fixed, found));
        match found {
            Some(found) => {
                let end = self
                    .floating_top(&next.signature, found.shift, fixed.bottom)
                    .unwrap_or(self.height)
                    .min(self.height - fixed.sure_bottom);
                self.append(&next, &fixed, &found);
                self.body = end.saturating_sub(fixed.sure_top);
                self.last = next;
                if self.rows() as usize > self.max_rows {
                    self.output.truncate(self.max_rows * self.width * 4);
                    Step::Full
                } else {
                    Step::Moved {
                        shift: found.shift as u32,
                        guessed: found.guessed,
                    }
                }
            }
            // A blinking caret or a small animation on content that did not move.
            _ if in_place.ratio <= 0.05 && in_place.evidence >= MIN_EVIDENCE => {
                self.refresh(&next, 0, self.height / 4, self.height);
                self.last = next;
                Step::Unchanged
            }
            _ => Step::NoMatch,
        }
    }

    /// Compare the whole frames as they are, to recognise content that did not move.
    fn compare_in_place(&self, next: &Signature) -> Candidate {
        let (mut differing, mut evidence) = (0u32, 0u32);
        for (index, cell) in next.cells.iter().enumerate() {
            if *cell != self.last.signature.cells[index] {
                differing += 1;
            } else if next.detail[index] {
                evidence += 1;
            }
        }
        Candidate {
            shift: 0,
            footer: 0,
            ratio: f64::from(differing) / f64::from((differing + evidence).max(1)),
            evidence,
            differing,
            edge_differing: 0,
        }
    }

    /// Columns left of the place where a scrollbar can be.
    fn content_columns(&self) -> usize {
        if self.columns > SCROLLBAR_CELLS * 2 {
            self.columns - SCROLLBAR_CELLS
        } else {
            self.columns
        }
    }

    fn fixed_parts(&self, next: &Signature) -> Fixed {
        let (columns, height) = (self.columns, self.height);
        let previous = &self.last.signature;
        let same = |row: usize, column: usize| {
            previous.cells[row * columns + column] == next.cells[row * columns + column]
        };
        let still = (0..columns)
            .map(|column| (0..height).all(|row| same(row, column)))
            .collect::<Vec<_>>();
        let compared = self.content_columns();
        let in_place = |row: &usize| (0..compared).all(|column| same(*row, column));
        let textured = |row: usize| {
            (0..compared).any(|column| !still[column] && next.detail[row * columns + column])
        };
        let top = (0..height).take_while(in_place).count();
        let bottom = (0..height)
            .rev()
            .take_while(in_place)
            .count()
            .min(height - top);
        let limit = height * 2 / 5;
        let sure_top = (0..top.min(limit))
            .rev()
            .find(|row| textured(*row))
            .map_or(0, |row| row + 1);
        let sure_bottom = (height - bottom.min(limit)..height)
            .find(|row| textured(*row))
            .map_or(0, |row| height - row);
        Fixed {
            still,
            top,
            bottom,
            sure_top,
            sure_bottom,
        }
    }

    /// Compare the rows that both frames show if the content moved by `shift`.
    fn compare(&self, next: &Signature, fixed: &Fixed, shift: usize) -> Candidate {
        let (columns, height) = (self.columns, self.height);
        // Leave out as much of the fixed rows as keeps a quarter of the area to compare.
        let keep = height / 4;
        let room = |other: usize| height.saturating_sub(other + shift + keep);
        let footer = fixed
            .bottom
            .min(room(fixed.sure_top).max(fixed.sure_bottom));
        let header = fixed.top.min(room(footer).max(fixed.sure_top));
        let (mut differing, mut evidence, mut edge_differing) = (0u32, 0u32, 0u32);
        let content = self.content_columns();
        for row in header..height.saturating_sub(footer + shift) {
            let new = row * columns;
            let old = (row + shift) * columns;
            for column in 0..columns {
                if fixed.still[column] {
                    continue;
                }
                if next.cells[new + column] != self.last.signature.cells[old + column] {
                    if column < content {
                        differing += 1;
                    } else {
                        edge_differing += 1;
                    }
                } else if column < content && next.detail[new + column] {
                    evidence += 1;
                }
            }
        }
        Candidate {
            shift,
            footer,
            ratio: f64::from(differing) / f64::from((differing + evidence).max(1)),
            evidence,
            differing,
            edge_differing,
        }
    }

    /// The rows of the new frame just above those that a `shift` step would append. They
    /// reach up far enough to hold detail that can tell neighbouring shifts apart.
    fn seam_rows(
        &self,
        next: &Signature,
        fixed: &Fixed,
        shift: usize,
        footer: usize,
    ) -> std::ops::Range<usize> {
        let end = self.height.saturating_sub(footer + shift);
        let (mut start, mut detail) = (end, 0);
        while start > fixed.sure_top && (end - start < SEAM_ROWS || detail < SEAM_DETAIL) {
            start -= 1;
            // Blank and rule lines cannot tell shifts apart.
            if next.plain[start] {
                continue;
            }
            detail += (0..self.content_columns())
                .filter(|column| {
                    let index = start * self.columns + column;
                    next.detail[index]
                        && next.textured[index]
                        && next.cells[index] != self.last.signature.cells[index]
                })
                .count() as u32;
        }
        start..end
    }

    /// Whether a row of the new frame and the old row that `shift` puts there are both blank
    /// or rule lines, so that a difference between them loses no content.
    fn both_plain(&self, next: &Signature, row: usize, shift: usize) -> bool {
        next.plain[row] && self.last.signature.plain[row + shift]
    }

    /// Whether the rows next to the seam continue what is already stitched. Each column of
    /// cells is judged by itself, so that a side column that moves differently is outvoted
    /// by the main column. A column that stayed in place says nothing about the movement.
    fn seam_matches(&self, next: &Signature, fixed: &Fixed, found: &Candidate) -> bool {
        let columns = self.columns;
        let previous = &self.last.signature.cells;
        let rows = self.seam_rows(next, fixed, found.shift, found.footer);
        let (mut agreeing, mut differing) = (0u32, 0u32);
        for column in (0..self.content_columns()).filter(|column| !fixed.still[*column]) {
            let (mut moved, mut detail, mut differs) = (false, false, false);
            for row in rows.clone() {
                let index = row * columns + column;
                let changed = next.cells[index] != previous[index];
                moved |= changed;
                if next.cells[index] == previous[index + found.shift * columns] {
                    // A flat cell matches its background at many distances.
                    detail |= changed && next.detail[index] && next.textured[index];
                } else {
                    differs |= !self.both_plain(next, row, found.shift);
                }
            }
            if !moved {
                continue;
            }
            if differs {
                differing += 1;
            } else if detail {
                agreeing += 1;
            }
        }
        agreeing > 0 && agreeing * 2 >= differing * 3
    }

    /// Whether the rows next to the seam speak against `found`: they do not continue what is
    /// stitched, and old content with detail should be there but is not. A flat placeholder
    /// that something loaded into does not count.
    fn seam_contradicts(&self, next: &Signature, fixed: &Fixed, found: &Candidate) -> bool {
        if self.seam_matches(next, fixed, found) {
            return false;
        }
        let columns = self.columns;
        let previous = &self.last.signature;
        // One or two columns can be the edges of an image that loaded; text is wider.
        let (mut lost, mut lost_columns) = (0, 0);
        for column in (0..self.content_columns()).filter(|column| !fixed.still[*column]) {
            let before = lost;
            for row in self.seam_rows(next, fixed, found.shift, found.footer) {
                let index = row * columns + column;
                let old = index + found.shift * columns;
                let cell = next.cells[index];
                if previous.detail[old]
                    && !self.both_plain(next, row, found.shift)
                    && cell != previous.cells[index]
                    && cell != previous.cells[old]
                {
                    lost += 1;
                }
            }
            lost_columns += u32::from(lost > before);
        }
        lost >= MIN_EVIDENCE && lost_columns > 2
    }

    /// The highest row of the lower half from which something stays in place while the content
    /// moves by `shift`: a bar, box or button that floats over it. Its cells are unchanged,
    /// although what was there before did not move on by `shift`. Columns that stay in place
    /// from further up are side columns, which no seam can avoid. Rows of the fixed `footer`
    /// are replaced at every step anyway.
    fn floating_top(&self, next: &Signature, shift: usize, footer: usize) -> Option<usize> {
        let columns = self.columns;
        let previous = &self.last.signature;
        let (mut top, mut cells) = (self.height, 0);
        for column in 0..columns {
            // The stuck cells of one element are less than a seam's height apart.
            let (mut first, mut last) = (0, None);
            for row in shift..self.height.saturating_sub(footer) {
                let index = row * columns + column;
                let old = previous.cells[index];
                if !previous.detail[index]
                    || next.cells[index] != old
                    || next.cells[index - shift * columns] == old
                {
                    continue;
                }
                if last.is_none_or(|last| row - last > SEAM_ROWS) {
                    first = row;
                }
                last = Some(row);
                if first >= self.height / 2 {
                    top = top.min(first);
                    cells += 1;
                }
            }
        }
        (cells >= MIN_EVIDENCE).then_some(top)
    }

    /// Whether a cell of the new frame shows old content that moved a row or two more or
    /// less than `shift`.
    fn nudged(&self, next: &Signature, row: usize, column: usize, shift: usize) -> bool {
        let old = row + shift;
        (old.saturating_sub(NUDGE)..=(old + NUDGE).min(self.height - 1)).any(|other| {
            other != old
                && next.cells[row * self.columns + column]
                    == self.last.signature.cells[other * self.columns + column]
        })
    }

    /// Whether a column is the same blank stretch in both frames around the seam, so that
    /// moving it by up to `NUDGE` rows there neither cuts nor doubles anything.
    fn blank_at(&self, next: &Signature, column: usize, shift: usize, seam: usize) -> bool {
        let columns = self.columns;
        let previous = &self.last.signature;
        let end = (seam + NUDGE + 1).min(self.height - shift);
        (seam.saturating_sub(NUDGE + 1)..end).all(|row| {
            let new = row * columns + column;
            let old = new + shift * columns;
            next.cells[new] == previous.cells[old] && !next.detail[new] && !previous.detail[old]
        })
    }

    /// Whether the frames can be joined above row `seam` of the new one: in the rows next to
    /// it every column continues exactly, or is a little off and blank at the seam itself.
    /// The result lists the columns that are off.
    fn clean_at(
        &self,
        next: &Signature,
        fixed: &Fixed,
        shift: usize,
        seam: usize,
    ) -> Option<Vec<bool>> {
        let columns = self.columns;
        let previous = &self.last.signature.cells;
        let mut off = vec![false; columns];
        let mut evidence = 0;
        for row in (fixed.sure_top..seam).rev() {
            for column in (0..self.content_columns()).filter(|column| !fixed.still[*column]) {
                let index = row * columns + column;
                if next.cells[index] == previous[index + shift * columns] {
                    evidence += u32::from(next.detail[index] && next.textured[index]);
                } else if self.nudged(next, row, column, shift) {
                    off[column] = true;
                } else {
                    return None;
                }
            }
            if seam - row >= SEAM_ROWS && evidence >= SEAM_DETAIL {
                break;
            }
        }
        let blank = (0..columns)
            .filter(|column| off[*column])
            .all(|column| self.blank_at(next, column, shift, seam));
        (evidence >= MIN_EVIDENCE && blank).then_some(off)
    }

    /// Whether old rows that a join at `seam` instead of `lowest` would drop are found in the
    /// new frame at a neighbouring distance, in a column that is exact above the seam. Then
    /// the distance changes below the seam, and content would be lost or doubled there.
    fn reappears(
        &self,
        next: &Signature,
        shift: usize,
        seam: usize,
        lowest: usize,
        off: &[bool],
    ) -> bool {
        let columns = self.columns;
        let previous = &self.last.signature;
        let nearest = shift.saturating_sub(NEIGHBOURS).max(1);
        (nearest..=shift + NEIGHBOURS)
            .filter(|other| *other != shift)
            .any(|other| {
                let mut seen = 0;
                for row in (seam + shift).max(other)..(lowest + shift).min(self.height) {
                    for column in (0..self.content_columns()).filter(|column| !off[*column]) {
                        let index = row * columns + column;
                        let cell = previous.cells[index];
                        if previous.detail[index]
                            && previous.textured[index]
                            && cell == next.cells[index - other * columns]
                            && cell != next.cells[index - shift * columns]
                        {
                            seen += 1;
                        }
                    }
                }
                seen >= MIN_EVIDENCE
            })
    }

    /// The lowest row of the new frame at which a `shift` step can be joined cleanly, at or
    /// above `lowest` and above anything that floats. The upper quarter is not used, because a
    /// header can appear there while scrolling.
    fn clean_seam(
        &self,
        next: &Signature,
        fixed: &Fixed,
        shift: usize,
        lowest: usize,
    ) -> Option<usize> {
        let ceiling = self
            .floating_top(next, shift, fixed.bottom)
            .map_or(lowest, |top| top.saturating_sub(shift + NUDGE + 1));
        let highest = (self.height / 4).max(fixed.sure_top + 1);
        (highest..=lowest.min(ceiling)).rev().find(|seam| {
            self.clean_at(next, fixed, shift, *seam)
                .is_some_and(|off| !self.reappears(next, shift, *seam, lowest, &off))
        })
    }

    /// Move the join of `found` up to a clean row. Without such a row it stays where it is,
    /// unless columns there are a little apart, which would cut or double a line.
    fn place_seam(&self, next: &Signature, fixed: &Fixed, mut found: Found) -> Option<Found> {
        let lowest = self.height.saturating_sub(found.footer + found.shift);
        if let Some(seam) = self.clean_seam(next, fixed, found.shift, lowest) {
            found.footer += lowest - seam;
            return Some(found);
        }
        let columns = self.columns;
        let previous = &self.last.signature.cells;
        let mut apart = 0;
        for row in self.seam_rows(next, fixed, found.shift, found.footer) {
            for column in (0..self.content_columns()).filter(|column| !fixed.still[*column]) {
                let index = row * columns + column;
                apart += u32::from(
                    next.detail[index]
                        && next.textured[index]
                        && next.cells[index] != previous[index + found.shift * columns]
                        && self.nudged(next, row, column, found.shift),
                );
            }
        }
        (apart < MIN_EVIDENCE).then_some(found)
    }

    /// A shift that explains only part of the area, for example because a header starts to
    /// stick or the page reflows. It must be far better than every unrelated shift, rest on
    /// plenty of detail, and be the only one among its neighbours that fits the seam.
    fn partial_shift(
        &self,
        next: &Signature,
        fixed: &Fixed,
        candidates: &[Candidate],
    ) -> Option<Found> {
        let evident = || {
            candidates
                .iter()
                .filter(|candidate| candidate.evidence >= MIN_EVIDENCE)
        };
        let best = evident().min_by(|a, b| a.ratio.total_cmp(&b.ratio))?;
        let related = |other: &Candidate| other.shift.abs_diff(best.shift) <= NEIGHBOURS;
        let unrelated = (best.ratio + MARGIN).max(UNRELATED);
        if best.ratio > PARTIAL || evident().any(|other| !related(other) && other.ratio < unrelated)
        {
            return None;
        }
        let plenty =
            || evident().filter(|candidate| related(candidate) && candidate.evidence >= PLENTY);
        let mut fitting = plenty()
            .filter(|candidate| self.seam_matches(next, fixed, candidate))
            .copied()
            .collect::<Vec<_>>();
        // Something that floats over the lower part, or columns that are a little apart, can
        // spoil those rows. The join then moves up, to the lowest row where the frames agree.
        if fitting.is_empty() {
            let raised = plenty()
                .filter_map(|candidate| {
                    let lowest = self
                        .height
                        .saturating_sub(candidate.footer + candidate.shift);
                    let seam = self.clean_seam(next, fixed, candidate.shift, lowest)?;
                    let footer = candidate.footer + lowest - seam;
                    Some((
                        seam,
                        Candidate {
                            footer,
                            ..*candidate
                        },
                    ))
                })
                .collect::<Vec<_>>();
            let lowest = raised.iter().map(|(seam, _)| *seam).max();
            fitting = raised
                .into_iter()
                .filter(|(seam, _)| Some(*seam) == lowest)
                .map(|(_, candidate)| candidate)
                .collect();
        }
        // If the seam allows several, the one that is far ahead over the whole overlap wins.
        let found = *fitting.iter().min_by(|a, b| a.ratio.total_cmp(&b.ratio))?;
        fitting
            .iter()
            // Distances a row or two apart can be two columns; the seam is chosen for both.
            .all(|other| {
                other.shift.abs_diff(found.shift) <= NUDGE || other.ratio >= found.ratio + MARGIN
            })
            .then(|| Found::new(found, false, true))
    }

    /// The shift that explains the new frame clearly better than the others, and whether
    /// `expected` had to decide between equally good ones.
    fn best_shift(&self, next: &Signature, fixed: &Fixed, expected: Option<u32>) -> Option<Found> {
        let minimum_overlap = (self.height / 10).max(8);
        let largest = self
            .height
            .saturating_sub(fixed.sure_top + fixed.sure_bottom + minimum_overlap);
        let candidates = (1..=largest)
            .map(|shift| self.compare(next, fixed, shift))
            .collect::<Vec<_>>();
        let tolerance = expected.map_or(0, |expected| (expected as usize / 25).max(3));
        let distance = |shift: usize| expected.map(|expected| shift.abs_diff(expected as usize));
        let near = |shift: usize| distance(shift).is_some_and(|distance| distance <= tolerance);

        let best = candidates
            .iter()
            .filter(|candidate| candidate.evidence >= MIN_EVIDENCE)
            .map(|candidate| candidate.ratio)
            .min_by(f64::total_cmp);
        let Some(best) = best.filter(|best| *best <= 0.35) else {
            // Plain background gives no evidence. The wheel distance is accepted only if
            // nothing contradicts it.
            return self.partial_shift(next, fixed, &candidates).or_else(|| {
                let expected = expected? as usize;
                candidates
                    .iter()
                    .find(|candidate| candidate.shift == expected && candidate.differing == 0)
                    .map(|candidate| Found::new(*candidate, true, false))
            });
        };
        let limit = best * 2.0 + 0.004;
        let (mut close, others): (Vec<_>, Vec<_>) = candidates
            .iter()
            .copied()
            .filter(|candidate| candidate.evidence >= MIN_EVIDENCE)
            .partition(|candidate| candidate.ratio <= limit);
        // Without a scrollbar, content at the right edge can tell the candidates apart.
        if close.iter().any(|candidate| candidate.edge_differing == 0) {
            close.retain(|candidate| candidate.edge_differing == 0);
        }
        // The rows next to the seam can tell apart what the whole overlap cannot.
        if close.len() > 1 {
            let fits = |candidate: &Candidate| self.seam_matches(next, fixed, candidate);
            if close.iter().any(fits) {
                close.retain(fits);
            }
        }
        let guessed = close.len() > 1;
        if guessed {
            close.retain(|candidate| near(candidate.shift));
        }
        let chosen = close
            .into_iter()
            .min_by_key(|candidate| distance(candidate.shift));

        let reliable = |chosen: &Candidate| {
            chosen.ratio <= EXACT
                || near(chosen.shift)
                || (expected.is_none()
                    && chosen.ratio <= 0.15
                    && others
                        .iter()
                        .all(|other| other.ratio >= chosen.ratio * 3.0 + 0.02))
        };
        chosen
            .filter(|chosen| reliable(chosen) && !self.seam_contradicts(next, fixed, chosen))
            .map(|chosen| Found::new(chosen, guessed, false))
            .or_else(|| self.partial_shift(next, fixed, &candidates))
    }

    /// Whether changed cells of the overlap are old content that moved by another distance.
    /// Copying them at `shift` would put rows in the wrong place.
    fn moved_apart(&self, next: &Signature, shift: usize, rows: std::ops::Range<usize>) -> bool {
        let columns = self.columns;
        let previous = &self.last.signature.cells;
        let mut explained = vec![0u32; self.height];
        for row in rows {
            for column in 0..self.content_columns() {
                let index = row * columns + column;
                let cell = next.cells[index];
                if !next.detail[index]
                    || cell == previous[index]
                    || cell == previous[index + shift * columns]
                {
                    continue;
                }
                for (other, count) in explained.iter_mut().enumerate().take(self.height - row) {
                    *count += u32::from(cell == previous[index + other * columns]);
                }
            }
        }
        explained.iter().any(|count| *count >= MOVED_APART)
    }

    fn append(&mut self, next: &Frame, fixed: &Fixed, found: &Found) {
        let (shift, footer) = (found.shift, found.footer);
        let stride = self.width * 4;
        // The footer at the end of the output is replaced by the new rows and the new footer.
        self.output.truncate(self.output.len() - footer * stride);
        self.output
            .extend_from_slice(&next.pixels[(self.height - footer - shift) * stride..]);
        let top = (self.height / 4).max(fixed.sure_top);
        let end = self.height - footer - shift;
        if !found.partial && !self.moved_apart(&next.signature, shift, top..end) {
            self.refresh(next, shift, top, end);
        }
    }

    /// Take newer pixels for overlapping cells that changed, such as an image that loaded
    /// late. Cells that stayed in place belong to fixed elements and are not copied. The
    /// upper part of the area is left alone, where a header can appear while scrolling.
    fn refresh(&mut self, next: &Frame, shift: usize, from: usize, to: usize) {
        let (columns, stride) = (self.columns, self.width * 4);
        let Some(start) = (self.output.len() / stride).checked_sub(self.height) else {
            return;
        };
        for row in from..to {
            for column in 0..columns {
                let cell = next.signature.cells[row * columns + column];
                if cell == self.last.signature.cells[(row + shift) * columns + column]
                    || cell == self.last.signature.cells[row * columns + column]
                {
                    continue;
                }
                let left = column * CELL * 4;
                let right = (left + CELL * 4).min(stride);
                let source = row * stride;
                let target = (start + row) * stride;
                self.output[target + left..target + right]
                    .copy_from_slice(&next.pixels[source + left..source + right]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: usize = 320;
    const HEIGHT: usize = 200;

    fn noise(x: usize, y: usize) -> u8 {
        let mut value = (x as u64 / 3) << 32 | y as u64;
        value = value.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        value ^= value >> 29;
        value = value.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        (value >> 56) as u8
    }

    /// A page of `rows` rows with the grey value of each pixel given by `value`.
    fn page(rows: usize, value: impl Fn(usize, usize) -> u8) -> Vec<u8> {
        let mut pixels = Vec::with_capacity(WIDTH * rows * 4);
        for y in 0..rows {
            for x in 0..WIDTH {
                let v = value(x, y);
                pixels.extend_from_slice(&[v, v, v, 255]);
            }
        }
        pixels
    }

    fn view(page: &[u8], offset: usize) -> Vec<u8> {
        page[offset * WIDTH * 4..(offset + HEIGHT) * WIDTH * 4].to_vec()
    }

    fn paint(frame: &mut [u8], x: usize, y: usize, width: usize, height: usize, value: u8) {
        for row in y..y + height {
            for column in x..x + width {
                frame[(row * WIDTH + column) * 4..][..3].fill(value);
            }
        }
    }

    fn stitch(frames: &[Vec<u8>], expected: Option<u32>) -> (Vec<Step>, u32, Vec<u8>) {
        let mut stitcher = Stitcher::new(WIDTH as u32, HEIGHT as u32, frames[0].clone(), 30_000);
        let steps = frames[1..]
            .iter()
            .map(|frame| stitcher.push(frame.clone(), expected))
            .collect();
        let (width, height, pixels) = stitcher.finish();
        assert_eq!(width as usize, WIDTH);
        assert_eq!(pixels.len(), WIDTH * height as usize * 4);
        (steps, height, pixels)
    }

    fn frames(page: &[u8], offsets: &[usize]) -> Vec<Vec<u8>> {
        offsets.iter().map(|offset| view(page, *offset)).collect()
    }

    fn moved(shift: u32) -> Step {
        Step::Moved {
            shift,
            guessed: false,
        }
    }

    #[test]
    fn known_shifts_are_reconstructed_exactly() {
        let content = page(700, noise);
        let (steps, height, pixels) = stitch(&frames(&content, &[0, 80, 170, 171, 270]), None);
        assert_eq!(steps, [moved(80), moved(90), moved(1), moved(99)]);
        assert_eq!(height, 470);
        assert!(pixels == content[..470 * WIDTH * 4]);
    }

    #[test]
    fn the_last_step_may_be_short() {
        let content = page(427, noise);
        let (steps, height, pixels) =
            stitch(&frames(&content, &[0, 100, 200, 227, 227]), Some(100));
        assert_eq!(steps, [moved(100), moved(100), moved(27), Step::Unchanged]);
        assert_eq!(height, 427);
        assert!(pixels == content);
    }

    #[test]
    fn sticky_header_and_footer_appear_once() {
        let content = page(700, noise);
        let shot = |offset| {
            let mut frame = view(&content, offset);
            for y in 0..30 {
                for x in 0..WIDTH {
                    let v = noise(x, 5000 + y);
                    frame[(y * WIDTH + x) * 4..][..3].fill(v);
                    let v = noise(x, 6000 + y);
                    frame[((HEIGHT - 30 + y) * WIDTH + x) * 4..][..3].fill(v);
                }
            }
            frame
        };
        let (steps, height, pixels) = stitch(&[shot(0), shot(60), shot(130), shot(150)], None);
        assert_eq!(steps, [moved(60), moved(70), moved(20)]);
        assert_eq!(height, 350);
        let mut wanted = shot(0)[..30 * WIDTH * 4].to_vec();
        wanted.extend_from_slice(&content[30 * WIDTH * 4..320 * WIDTH * 4]);
        wanted.extend_from_slice(&shot(150)[(HEIGHT - 30) * WIDTH * 4..]);
        assert!(pixels == wanted);
    }

    #[test]
    fn nearly_identical_rows_are_told_apart() {
        // Rows of 20 pixels that differ only in a few pixels of a "number".
        let content = page(700, |x, y| {
            if (8..24).contains(&x) && (4..14).contains(&(y % 20)) {
                noise(x, y / 20 * 20 + y % 20)
            } else if y % 20 == 0 {
                90
            } else if x >= 40 && (4..14).contains(&(y % 20)) {
                noise(x, y % 20)
            } else {
                255
            }
        });
        let (steps, height, pixels) = stitch(&frames(&content, &[0, 80, 160, 195]), None);
        assert_eq!(steps, [moved(80), moved(80), moved(35)]);
        assert_eq!(height, 395);
        assert!(pixels == content[..395 * WIDTH * 4]);
    }

    #[test]
    fn identical_rows_need_the_wheel_distance() {
        let content = page(700, |x, y| noise(x, y % 20));
        let shots = frames(&content, &[0, 70]);
        let (steps, height, _) = stitch(&shots, None);
        assert_eq!(steps, [Step::NoMatch]);
        assert_eq!(height, HEIGHT as u32);
        let (steps, height, pixels) = stitch(&shots, Some(70));
        assert_eq!(
            steps,
            [Step::Moved {
                shift: 70,
                guessed: true
            }]
        );
        assert_eq!(height, 270);
        assert!(pixels == content[..270 * WIDTH * 4]);
    }

    #[test]
    fn plain_areas_are_crossed() {
        // A blank stretch taller than half of the area between two textured parts.
        let content = page(800, |x, y| {
            if (210..350).contains(&y) {
                255
            } else {
                noise(x, y)
            }
        });
        let offsets = [0, 60, 120, 180, 240, 300, 360];
        let (steps, height, pixels) = stitch(&frames(&content, &offsets), Some(60));
        assert!(steps
            .iter()
            .all(|step| matches!(step, Step::Moved { shift: 60, .. })));
        assert_eq!(height, 560);
        assert!(pixels == content[..560 * WIDTH * 4]);
    }

    #[test]
    fn small_animations_and_a_caret_do_not_disturb() {
        let content = page(700, noise);
        let mut shots = frames(&content, &[0, 80, 160, 160]);
        for (index, shot) in shots.iter_mut().enumerate() {
            paint(shot, 100, 100, 12, 12, index as u8 * 60);
        }
        let (steps, height, _) = stitch(&shots, Some(80));
        assert_eq!(steps, [moved(80), moved(80), Step::Unchanged]);
        assert_eq!(height, 360);
    }

    #[test]
    fn a_scrollbar_and_a_fixed_sidebar_do_not_disturb() {
        let content = page(700, noise);
        let shots = [0, 80, 160]
            .map(|offset| {
                let mut shot = view(&content, offset);
                paint(&mut shot, 0, 0, 48, HEIGHT, 40);
                paint(&mut shot, 0, 90, 40, 8, 200);
                paint(&mut shot, WIDTH - 12, 0, 12, HEIGHT, 230);
                paint(&mut shot, WIDTH - 10, offset / 4, 8, 50, 120);
                shot
            })
            .to_vec();
        let (steps, height, _) = stitch(&shots, None);
        assert_eq!(steps, [moved(80), moved(80)]);
        assert_eq!(height, 360);
    }

    #[test]
    fn a_large_scrollbar_thumb_does_not_outweigh_sparse_content() {
        // Mostly white rows with a little "text", beside a long thumb that moves.
        let content = page(700, |x, y| {
            if (32..80).contains(&x) && (4..10).contains(&(y % 37)) {
                noise(x, y)
            } else {
                255
            }
        });
        let shots = [0, 40, 80, 120]
            .map(|offset| {
                let mut shot = view(&content, offset);
                paint(&mut shot, WIDTH - 15, 0, 15, HEIGHT, 240);
                paint(&mut shot, WIDTH - 13, offset / 2, 11, 100, 130);
                shot
            })
            .to_vec();
        let (steps, height, _) = stitch(&shots, None);
        assert_eq!(steps, [moved(40), moved(40), moved(40)]);
        assert_eq!(height, 320);
    }

    #[test]
    fn a_large_late_image_is_joined_and_taken_over() {
        let mut content = page(700, noise);
        paint(&mut content, 48, 140, 200, 120, 60);
        let mut shots = frames(&content, &[0, 60]);
        // The image at rows 140..260 was still a flat placeholder in the first frame.
        paint(&mut shots[0], 48, 140, 200, 60, 187);
        let (steps, height, pixels) = stitch(&shots, Some(60));
        assert_eq!(steps, [moved(60)]);
        assert_eq!(height, 260);
        assert!(pixels == content[..260 * WIDTH * 4]);
    }

    #[test]
    fn content_that_loads_late_is_refreshed() {
        let content = page(700, noise);
        let mut shots = frames(&content, &[0, 60, 120]);
        // Rows 150..190 of the page were still empty in the first frame.
        paint(&mut shots[0], 0, 150, WIDTH, 40, 210);
        let (steps, height, pixels) = stitch(&shots, Some(60));
        assert_eq!(steps, [moved(60), moved(60)]);
        assert_eq!(height, 320);
        assert!(pixels == content[..320 * WIDTH * 4]);
    }

    #[test]
    fn no_movement_adds_nothing() {
        let content = page(300, noise);
        let (steps, height, pixels) = stitch(&frames(&content, &[0, 0, 0]), Some(50));
        assert_eq!(steps, [Step::Unchanged, Step::Unchanged]);
        assert_eq!(height, HEIGHT as u32);
        assert!(pixels == view(&content, 0));
    }

    #[test]
    fn unrelated_frames_are_not_joined() {
        let content = page(900, noise);
        for expected in [None, Some(80)] {
            let (steps, height, _) = stitch(&frames(&content, &[0, 600]), expected);
            assert_eq!(steps, [Step::NoMatch]);
            assert_eq!(height, HEIGHT as u32);
        }
    }

    #[test]
    fn a_jump_past_the_overlap_of_a_table_is_refused() {
        let content = page(1200, |x, y| {
            if (8..40).contains(&x) && (4..14).contains(&(y % 20)) {
                noise(x, y)
            } else {
                noise(x, y % 20)
            }
        });
        for expected in [None, Some(80)] {
            let (steps, height, _) = stitch(&frames(&content, &[0, 500]), expected);
            assert_eq!(steps, [Step::NoMatch]);
            assert_eq!(height, HEIGHT as u32);
        }
    }

    #[test]
    fn the_height_limit_is_respected() {
        let content = page(700, noise);
        let mut stitcher = Stitcher::new(WIDTH as u32, HEIGHT as u32, view(&content, 0), 250);
        assert_eq!(stitcher.push(view(&content, 40), None), moved(40));
        assert_eq!(stitcher.push(view(&content, 80), None), Step::Full);
        let (_, height, pixels) = stitcher.finish();
        assert_eq!(height, 250);
        assert!(pixels == content[..250 * WIDTH * 4]);
    }

    /// The part of the pixels from column `left` to the right edge.
    fn columns_from(pixels: &[u8], left: usize) -> Vec<u8> {
        pixels
            .chunks(WIDTH * 4)
            .flat_map(|row| row[left * 4..].iter().copied())
            .collect()
    }

    #[test]
    fn a_header_and_a_side_column_that_start_to_stick() {
        // A banner of 40 rows, then a header and a side column that scroll up with the
        // page until the header reaches the top, and stay there.
        let content = page(900, noise);
        let shot = |offset: usize| {
            let mut frame = view(&content, offset);
            let top = 40 - offset.min(40);
            for y in top..HEIGHT {
                for x in 0..64 {
                    let v = noise(x + 1000, y - top);
                    frame[(y * WIDTH + x) * 4..][..3].fill(v);
                }
            }
            for y in 0..30 {
                for x in 0..WIDTH {
                    let v = noise(x, 5000 + y);
                    frame[((top + y) * WIDTH + x) * 4..][..3].fill(v);
                }
            }
            frame
        };
        for expected in [None, Some(60)] {
            let shots = [shot(0), shot(60), shot(120), shot(180)];
            let (steps, height, pixels) = stitch(&shots, expected);
            assert_eq!(steps, [moved(60), moved(60), moved(60)]);
            assert_eq!(height, 380);
            // The header is where the first frame had it, and nowhere else.
            assert!(pixels[..HEIGHT * WIDTH * 4] == shot(0)[..]);
            let below = &content[HEIGHT * WIDTH * 4..380 * WIDTH * 4];
            assert!(columns_from(&pixels[HEIGHT * WIDTH * 4..], 64) == columns_from(below, 64));
        }
    }

    /// Frames 60 rows apart, where the rows of the second frame above `boundary` moved
    /// `above` rows instead.
    fn reflowed(content: &[u8], boundary: usize, above: usize) -> [Vec<u8>; 2] {
        let mut second = view(content, 60);
        second[..boundary * WIDTH * 4]
            .copy_from_slice(&view(content, above)[..boundary * WIDTH * 4]);
        [view(content, 0), second]
    }

    #[test]
    fn a_reflow_above_the_seam_is_joined_correctly() {
        let content = page(700, noise);
        // The reflowed part is the smaller part of the overlap, then the larger one.
        for boundary in [30, 60, 90, 110] {
            for above in [59, 61, 63] {
                for expected in [None, Some(60), Some(above as u32)] {
                    let (steps, height, pixels) =
                        stitch(&reflowed(&content, boundary, above), expected);
                    let context = (boundary, above, expected);
                    assert_eq!(steps, [moved(60)], "{context:?}");
                    assert_eq!(height, 260, "{context:?}");
                    assert!(pixels == content[..260 * WIDTH * 4], "{context:?}");
                }
            }
        }
    }

    #[test]
    fn a_reflow_at_the_seam_is_never_joined_wrongly() {
        let content = page(700, noise);
        for boundary in 115..=150 {
            for above in [59, 61] {
                for expected in [None, Some(60), Some(above as u32)] {
                    let (steps, height, pixels) =
                        stitch(&reflowed(&content, boundary, above), expected);
                    if steps == [Step::NoMatch] {
                        continue;
                    }
                    let context = (boundary, above, expected);
                    let Step::Moved { shift, .. } = steps[0] else {
                        panic!("{steps:?} {context:?}");
                    };
                    let shift = shift as usize;
                    assert_eq!(height as usize, HEIGHT + shift, "{context:?}");
                    if boundary < HEIGHT - 61 {
                        // Both frames show the boundary, so the page must be exact.
                        assert_eq!(shift, 60, "{context:?}");
                        assert!(pixels == content[..260 * WIDTH * 4], "{context:?}");
                    } else {
                        // Below the seam only the second frame shows it, and is taken as it is.
                        let second = &reflowed(&content, boundary, above)[1];
                        assert!(
                            pixels[HEIGHT * WIDTH * 4..] == second[(HEIGHT - shift) * WIDTH * 4..],
                            "{context:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_bar_taller_than_what_stays_in_place_moves_the_join_up() {
        // A fixed bar of 20 rows with a fade of 8 rows above it that lets the page through.
        let content = page(900, noise);
        let shot = |offset: usize| {
            let mut frame = view(&content, offset);
            for y in HEIGHT - 28..HEIGHT {
                for x in 0..WIDTH {
                    let v = if y < HEIGHT - 20 {
                        noise(x, offset + y) / 2
                    } else {
                        noise(x, 6000 + y)
                    };
                    frame[(y * WIDTH + x) * 4..][..3].fill(v);
                }
            }
            frame
        };
        for expected in [None, Some(60)] {
            let shots = [shot(0), shot(60), shot(120)];
            let (steps, height, pixels) = stitch(&shots, expected);
            assert_eq!(steps, [moved(60), moved(60)]);
            assert_eq!(height, 320);
            assert!(pixels[..292 * WIDTH * 4] == content[..292 * WIDTH * 4]);
            assert!(pixels[292 * WIDTH * 4..] == shot(120)[172 * WIDTH * 4..]);
        }
    }

    /// Frames 60 rows apart with something painted at the same place in each.
    fn floating(content: &[u8], x: usize, y: usize, width: usize, height: usize) -> Vec<Vec<u8>> {
        let mut shots = frames(content, &[0, 60, 120, 180]);
        for shot in &mut shots {
            for row in 0..height {
                for column in 0..width {
                    let v = noise(x + column + 2000, row + 9000);
                    shot[((y + row) * WIDTH + x + column) * 4..][..3].fill(v);
                }
            }
        }
        shots
    }

    #[test]
    fn a_floating_button_appears_once_at_the_end() {
        let content = page(900, noise);
        for expected in [None, Some(60)] {
            let shots = floating(&content, 208, 140, 40, 36);
            let (steps, height, pixels) = stitch(&shots, expected);
            assert_eq!(steps, [moved(60), moved(60), moved(60)]);
            assert_eq!(height, 380);
            let mut wanted = content[..180 * WIDTH * 4].to_vec();
            wanted.extend_from_slice(&shots[3]);
            assert!(pixels == wanted);
        }
    }

    #[test]
    fn a_bar_over_part_of_the_width_appears_once_at_the_end() {
        // 15% of the height, a little above the bottom.
        let content = page(900, noise);
        for expected in [None, Some(60)] {
            let shots = floating(&content, 16, 156, 240, 30);
            let (steps, height, pixels) = stitch(&shots, expected);
            assert_eq!(steps, [moved(60), moved(60), moved(60)]);
            assert_eq!(height, 380);
            let mut wanted = content[..180 * WIDTH * 4].to_vec();
            wanted.extend_from_slice(&shots[3]);
            assert!(pixels == wanted);
        }
    }

    #[test]
    fn the_part_that_scrolls_ends_above_what_floats() {
        let content = page(900, noise);
        let shots = floating(&content, 0, 160, WIDTH, 30);
        let mut stitcher = Stitcher::new(WIDTH as u32, HEIGHT as u32, shots[0].clone(), 30_000);
        assert_eq!(stitcher.push(shots[1].clone(), None), moved(60));
        assert_eq!(stitcher.body_height(), 160);
    }

    /// Two columns of \"text\" lines with blank space between the lines. The right column
    /// is `lag` rows further down in the second frame than the left one.
    fn columns(blank: bool, lag: usize) -> [Vec<u8>; 2] {
        let content = |x: usize, y: usize| {
            let right = x >= 192;
            // Lines of the right column can share their blank space with the left ones.
            let line = y % 20;
            if (176..192).contains(&x) || (blank && !(4..13).contains(&line)) {
                255
            } else if right && !blank && y.is_multiple_of(2) {
                noise(x, y / 2)
            } else {
                noise(x, y)
            }
        };
        let shot = |offset: usize, lag: usize| {
            page(HEIGHT, |x, y| {
                content(x, offset + y + if x >= 192 { lag } else { 0 })
            })
        };
        [shot(0, 0), shot(60, lag)]
    }

    #[test]
    fn columns_that_are_a_little_apart_are_joined_in_blank_space() {
        for lag in [1, 2] {
            for expected in [None, Some(60)] {
                let shots = columns(true, lag);
                let (steps, height, pixels) = stitch(&shots, expected);
                assert_eq!(steps, [moved(60)], "{lag}");
                assert_eq!(height, 260);
                // Every line is whole: each side shows one of the frames' versions of a line.
                let both = columns(true, 0);
                let (_, _, straight) = stitch(&both, expected);
                assert!(left_of(&pixels, 176) == left_of(&straight, 176), "{lag}");
                let lines = |pixels: &[u8]| {
                    columns_from(pixels, 192)
                        .chunks((WIDTH - 192) * 4)
                        .collect::<Vec<_>>()
                        .split(|row| row.iter().all(|value| *value == 255))
                        .filter(|line| !line.is_empty())
                        .map(<[&[u8]]>::concat)
                        .collect::<Vec<_>>()
                };
                assert!(lines(&pixels) == lines(&straight), "{lag}");
            }
        }
    }

    #[test]
    fn columns_that_are_apart_without_blank_space_are_refused() {
        for expected in [None, Some(60)] {
            let (steps, height, _) = stitch(&columns(false, 1), expected);
            assert_eq!(steps, [Step::NoMatch]);
            assert_eq!(height, HEIGHT as u32);
        }
    }

    /// The part of the pixels from the left edge to column `right`.
    fn left_of(pixels: &[u8], right: usize) -> Vec<u8> {
        pixels
            .chunks(WIDTH * 4)
            .flat_map(|row| row[..right * 4].iter().copied())
            .collect()
    }
}
