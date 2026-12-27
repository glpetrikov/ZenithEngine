//! Letters made of lines: enough to read a name and a number.

use glam::Vec2;

/// How wide a letter is with the gap after it, in heights of a line.
const ADVANCE: f32 = 0.95;

/// The lines of `letter`: each word is a line from point to point, a point is
/// its x (0 to 4) and its y (0 to 6). `None`: there is no such letter.
const fn shape(letter: char) -> Option<&'static str> {
	Some(match letter.to_ascii_uppercase() {
		' ' => "",
		'A' => "0004264440 0242",
		'B' => "00063645443303 3342413000",
		'C' => "4536160501103041",
		'D' => "00062644422000",
		'E' => "46060040 0333",
		'F' => "460600 0333",
		'G' => "45361605011030414323",
		'H' => "0006 4046 0343",
		'I' => "1030 2026 1636",
		'J' => "3631201001",
		'K' => "0006 460340",
		'L' => "060040",
		'M' => "0006234640",
		'N' => "00064046",
		'O' => "100105163645413010",
		'P' => "00063645443303",
		'Q' => "100105163645413010 2240",
		'R' => "00063645443303 2340",
		'S' => "453616050413334241301001",
		'T' => "0646 2620",
		'U' => "060110304146",
		'V' => "062046",
		'W' => "0610233046",
		'X' => "0046 0640",
		'Y' => "062346 2320",
		'Z' => "06460040",
		'0' => "100105163645413010 1135",
		'1' => "152620 1030",
		'2' => "05163645440040",
		'3' => "0516364544334241301001 1333",
		'4' => "30360242",
		'5' => "460604344341301001",
		'6' => "4536160501103041423303",
		'7' => "064610",
		'8' => "130405163645443313 1302011030414233",
		'9' => "4313040516364541301001",
		'.' => "1020",
		',' => "2110",
		':' => "2122 2425",
		'-' => "0343",
		'+' => "0343 2125",
		'=' => "0242 0444",
		'_' => "0040",
		'/' => "0046",
		'%' => "0046 0506161505 3031414030",
		'(' => "36242230",
		')' => "16242210",
		'<' => "450341",
		'>' => "054301",
		'\'' => "2624",
		_ => return None,
	})
}

/// `text` as lines, from its lower left corner on, in heights of a line. A
/// letter that is not known is a box.
pub fn strokes(text: &str) -> Vec<[Vec2; 2]> {
	const BOX: &str = "0006464000";
	let mut lines = Vec::new();
	let mut x = 0.0;
	for letter in text.chars() {
		for line in shape(letter).unwrap_or(BOX).split(' ') {
			let points: Vec<Vec2> = line
				.as_bytes()
				.as_chunks::<2>()
				.0
				.iter()
				.map(|point| {
					let [across, up] = point.map(|digit| f32::from(digit - b'0') / 6.0);
					Vec2::new(across + x, up)
				})
				.collect();
			lines.extend(points.windows(2).map(|ends| [ends[0], ends[1]]));
		}
		x += ADVANCE;
	}
	lines
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn every_letter_is_in_its_place() {
		for letter in (' '..='~').filter(|letter| shape(*letter).is_some()) {
			let text = shape(letter).unwrap_or_default();
			for line in text.split(' ').filter(|line| !line.is_empty()) {
				assert!(line.len() >= 4 && line.len() % 2 == 0, "{letter}: {line}");
				for point in line.as_bytes().as_chunks::<2>().0 {
					assert!(
						(b'0'..=b'4').contains(&point[0]) && (b'0'..=b'6').contains(&point[1]),
						"{letter}: {line}"
					);
				}
			}
		}
		assert!(('a'..='z').chain('0'..='9').all(|letter| shape(letter).is_some()));
	}

	#[test]
	fn letters_stand_side_by_side() {
		let text = strokes("L L");
		assert_eq!(text.len(), 4);
		assert!((text[2][0].x - (ADVANCE + ADVANCE)).abs() < 1e-6);
		// What is not known is a box.
		assert_eq!(strokes("\u{416}").len(), 4);
	}
}
