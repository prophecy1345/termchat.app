//! ADR-104: a chapter cut into pages that fit a screen. The apps measure the
//! lines, each with its own fonts; where a page ends is decided here for all.

/// A paragraph or a picture as an app laid it out.
pub struct Block {
    /// The height of each line; of a picture, one.
    pub lines: Vec<f32>,
    /// The space below it.
    pub after: f32,
    /// It does not stay alone at the bottom of a page.
    pub heading: bool,
}

/// Where each page begins: a block and a line in it. There is always a page.
/// A line taller than a page has one of its own.
pub fn cut(blocks: &[Block], height: f32) -> Vec<(u32, u32)> {
    let mut pages = vec![(0, 0)];
    let mut used = 0.0;
    for (b, block) in blocks.iter().enumerate() {
        // Headings in a row, and the first line after them, go together.
        if block.heading && !b.checked_sub(1).is_some_and(|p| blocks[p].heading) {
            let run = blocks[b..].iter().take_while(|b| b.heading);
            let (count, tall) = run.fold((0, 0.0), |(n, sum), b| {
                (n + 1, sum + b.lines.iter().sum::<f32>() + b.after)
            });
            let next = blocks.get(b + count).and_then(|b| b.lines.first());
            if used > 0.0 && used + tall + next.unwrap_or(&0.0) > height {
                pages.push((b as u32, 0));
                used = 0.0;
            }
        }
        for (l, line) in block.lines.iter().enumerate() {
            if used > 0.0 && used + line > height {
                pages.push((b as u32, l as u32));
                used = 0.0;
            }
            used += line;
        }
        used += block.after;
    }
    pages
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: usize, heading: bool) -> Block {
        Block {
            lines: vec![10.0; lines],
            after: 5.0,
            heading,
        }
    }

    #[test]
    fn every_line_is_on_one_page_and_fits() {
        let mut blocks: Vec<_> = (0..60).map(|n| text(n * 7 % 23 + 1, n % 9 == 0)).collect();
        blocks[30].lines = vec![500.0];
        for height in [1.0, 10.0, 37.0, 100.0, 480.0, 1e9] {
            let pages = cut(&blocks, height);
            // Each begins after the one before: no line is lost or shown twice.
            assert!(pages[0] == (0, 0) && pages.is_sorted_by(|a, b| a < b));
            for (n, from) in pages.iter().enumerate() {
                let to = pages.get(n + 1).copied().unwrap_or((60, 0));
                let (mut tall, mut lines) = (0.0, 0);
                for (b, block) in blocks.iter().enumerate() {
                    for (l, line) in block.lines.iter().enumerate() {
                        if (*from..to).contains(&(b as u32, l as u32)) {
                            // The space above it counts, below the last not.
                            tall += line + if l == 0 && lines > 0 { 5.0 } else { 0.0 };
                            lines += 1;
                        }
                    }
                }
                assert!(lines == 1 || lines > 1 && tall <= height, "{height} {n}");
            }
        }
    }

    #[test]
    fn a_heading_goes_with_what_follows() {
        // 45 of 80 are used: both headings fit, the text after them does not.
        let blocks = [text(4, false), text(1, true), text(1, true), text(9, false)];
        assert_eq!(cut(&blocks, 80.0), [(0, 0), (1, 0), (3, 5)]);
        // A heading taller than a page, and one with nothing after it.
        assert_eq!(cut(&[text(3, true)], 20.0), [(0, 0), (0, 2)]);
        assert_eq!(cut(&[], 20.0), [(0, 0)]);
    }
}
