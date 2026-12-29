//! Narrows lists of titles down by when they came out, how they are rated and how long they are.

use std::time::SystemTime;

use crate::offline::timestamp;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Released {
    #[default]
    Any,
    ThisYear,
    LastFiveYears,
    /// The ten years from this one on.
    Decade(i32),
    Before1970,
}

impl Released {
    pub const ALL: [Self; 10] = [
        Self::Any,
        Self::ThisYear,
        Self::LastFiveYears,
        Self::Decade(2020),
        Self::Decade(2010),
        Self::Decade(2000),
        Self::Decade(1990),
        Self::Decade(1980),
        Self::Decade(1970),
        Self::Before1970,
    ];

    pub fn label(self) -> String {
        match self {
            Self::Any => "Any".into(),
            Self::ThisYear => "This year".into(),
            Self::LastFiveYears => "Last 5 years".into(),
            Self::Decade(from) => format!("{from}s"),
            Self::Before1970 => "Before 1970".into(),
        }
    }

    /// The first and the last year of it.
    pub fn years(self) -> Option<(i32, i32)> {
        self.years_in(this_year())
    }

    fn years_in(self, now: i32) -> Option<(i32, i32)> {
        match self {
            Self::Any => None,
            Self::ThisYear => Some((now, now)),
            Self::LastFiveYears => Some((now - 4, now)),
            Self::Decade(from) => Some((from, from + 9)),
            Self::Before1970 => Some((1880, 1969)),
        }
    }
}

fn this_year() -> i32 {
    timestamp(SystemTime::now()).get(..4).and_then(|y| y.parse().ok()).unwrap_or(2026)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Length {
    #[default]
    Any,
    /// From the first number of minutes to just below the second.
    Between(u32, u32),
}

/// Longer than anything is.
const NO_END: u32 = 10_000;

impl Length {
    pub const ALL: [Self; 6] = [
        Self::Any,
        Self::Between(0, 30),
        Self::Between(30, 60),
        Self::Between(60, 90),
        Self::Between(90, 120),
        Self::Between(120, NO_END),
    ];

    pub fn label(self) -> String {
        match self {
            Self::Any => "Any".into(),
            Self::Between(0, to) => format!("Under {to} min"),
            Self::Between(from, NO_END) => format!("{from} min or more"),
            Self::Between(from, to) => format!("{from} to {to} min"),
        }
    }

    pub fn has(self, minutes: f64) -> bool {
        match self {
            Self::Any => true,
            // Without a length, it isn't known to be short.
            Self::Between(from, to) => minutes > 0.0 && minutes >= from as f64 && minutes < to as f64,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Filter {
    pub released: Released,
    /// Out of 10. 0 is for all.
    pub rating: u8,
    pub length: Length,
}

impl Filter {
    pub const RATINGS: [u8; 6] = [0, 5, 6, 7, 8, 9];

    pub fn is_on(&self) -> bool {
        *self != Self::default()
    }

    /// Whether a title passes, as far as its year and rating go.
    pub fn has(&self, year: Option<i32>, rating: Option<f64>) -> bool {
        let in_time = self.released.years().is_none_or(|(from, to)| year.is_some_and(|y| (from..=to).contains(&y)));
        in_time && (self.rating == 0 || rating.is_some_and(|r| r >= self.rating as f64))
    }
}

pub fn rating_label(rating: u8) -> String {
    if rating == 0 { "Any".into() } else { format!("★ {rating} and up") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_filter_goes_by_year_and_rating() {
        assert!(Filter::default().has(None, None) && !Filter::default().is_on());
        let nineties = Filter { released: Released::Decade(1990), rating: 7, length: Length::Any };
        assert!(nineties.has(Some(1990), Some(7.0)) && nineties.has(Some(1999), Some(9.1)));
        assert!(!nineties.has(Some(2000), Some(9.0)) && !nineties.has(Some(1995), Some(6.9)));
        assert!(!nineties.has(None, Some(9.0)) && !nineties.has(Some(1995), None));
        assert_eq!(Released::LastFiveYears.years_in(2026), Some((2022, 2026)));
        assert!(this_year() >= 2026);
    }

    #[test]
    fn lengths_have_no_gaps() {
        for minutes in [1.0, 29.9, 30.0, 59.99, 60.0, 90.0, 119.5, 120.0, 400.0] {
            assert_eq!(Length::ALL[1..].iter().filter(|l| l.has(minutes)).count(), 1, "{minutes}");
        }
        assert!(!Length::Between(0, 30).has(0.0) && Length::Any.has(0.0));
    }
}
