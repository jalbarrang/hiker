//! System-under-test for the hiker worked example.
//!
//! Correspondence is BY CONVENTION: the struct names, field names, and function
//! names here must match `.hiker/geofence.tent`. The generated proptest in
//! `tests/hiker_generated.rs` constructs these structs and calls these
//! functions.
//!
//! Run the correct version:        cargo test -p geofence
//! Run the buggy version (fails):  cargo test -p geofence --features buggy

/// A single coordinate pair. Latitude and longitude are independent axes.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub lat: i64,
    pub lon: i64,
}

/// An axis-aligned geographic box, `[south, north]` by `[west, east]`.
#[derive(Debug, Clone, PartialEq)]
pub struct GeoBox {
    pub south: i64,
    pub north: i64,
    pub west: i64,
    pub east: i64,
}

/// Two boxes overlap iff their latitude ranges intersect AND their longitude
/// ranges intersect.
pub fn overlaps(a: &GeoBox, b: &GeoBox) -> bool {
    a.south <= b.north && b.south <= a.north && a.west <= b.east && b.west <= a.east
}

/// A place is inside a box iff its latitude is within `[south, north]` and its
/// longitude within `[west, east]`.
///
/// Implemented by treating the place as a zero-area box and reusing `overlaps`.
/// Kept honest by writing `lat` into the latitude slots and `lon` into the
/// longitude slots.
#[cfg(not(feature = "buggy"))]
pub fn contains(b: &GeoBox, p: &Place) -> bool {
    let point = GeoBox {
        south: p.lat,
        north: p.lat,
        west: p.lon,
        east: p.lon,
    };
    overlaps(&point, b)
}

/// The bug, made concrete: the two axes are crossed.
///
/// To reuse `overlaps`, the place is turned into a degenerate box — but
/// latitude is written into the longitude slots and longitude into the
/// latitude slots. The diff looks reasonable and passes square-box tests, yet
/// it answers "contained" for a point inside on one axis and outside on the
/// other. The generated proptest, whose oracle pins each coordinate to its own
/// axis, catches exactly that.
#[cfg(feature = "buggy")]
pub fn contains(b: &GeoBox, p: &Place) -> bool {
    let point = GeoBox {
        south: p.lon, // BUG: longitude in the latitude slot
        north: p.lon,
        west: p.lat, // BUG: latitude in the longitude slot
        east: p.lat,
    };
    overlaps(&point, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlaps_basic() {
        let a = GeoBox {
            south: 0,
            north: 10,
            west: 0,
            east: 10,
        };
        let b = GeoBox {
            south: 5,
            north: 15,
            west: 5,
            east: 15,
        };
        assert!(overlaps(&a, &b));
        let c = GeoBox {
            south: 20,
            north: 30,
            west: 20,
            east: 30,
        };
        assert!(!overlaps(&a, &c));
    }

    #[test]
    fn contains_inside_and_outside() {
        // A square box: with equal latitude and longitude ranges, crossing the
        // axes is invisible, so this passes even with the buggy implementation.
        // The generated property test is what catches the crossed axes.
        let b = GeoBox {
            south: 0,
            north: 10,
            west: 0,
            east: 10,
        };
        assert!(contains(&b, &Place { lat: 5, lon: 5 }));
        assert!(!contains(&b, &Place { lat: 50, lon: 50 }));
    }
}
