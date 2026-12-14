//! Hint label generation and assignment.

mod short;

use std::fmt;

use crate::atspi::Element;
use crate::geometry::PhysicalRect;

/// The full lowercase alphabet, ordered by ergonomics.
const ALPHABET: &[u8] = b"hjklasdfgyuiopqwertnmzxcvb";

/// A label assigned to an on-screen target.
#[derive(Debug, Clone)]
pub struct Hint {
    pub label: String,
    pub rect: PhysicalRect,
    pub element: Element,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum HintStyle {
    /// Variable-width codes.
    #[default]
    #[value(name = "short")]
    Short,
}

impl HintStyle {
    pub fn as_str(self) -> &'static str {
        match self {
            HintStyle::Short => "short",
        }
    }
}

impl fmt::Display for HintStyle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Assign labels to located elements in accessibility-tree pre-order.
pub fn assign(located: &[(Element, PhysicalRect)], style: HintStyle) -> Vec<Hint> {
    let labels = match style {
        HintStyle::Short => short::labels(located.len()),
    };
    located
        .iter()
        .zip(labels)
        .map(|((element, rect), label)| Hint {
            label,
            rect: *rect,
            element: element.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::ValueEnum;

    #[test]
    fn hint_style_round_trips_through_display() {
        for s in HintStyle::value_variants() {
            assert_eq!(HintStyle::from_str(&s.to_string(), false), Ok(*s));
        }
    }
}
