//! Demo / ending macro (`*.MAC`) recordings.
//!
//! A macro is a list of records. Each record is one `inputFlags` byte (bit 0
//! X axis, bit 1 Y axis, bit 2 button 1, bit 3 button 2, bit 4 key), then
//! one value byte per set bit (LSB first), then the time of the *next*
//! record: one byte below `0x80`, or `0x80 | low7` followed by a byte holding
//! the bits above 7. The first record applies at tick 0 and the last record
//! has no time.
//!
//! The pairing was checked against DOS: in `END2.MAC` the first record
//! presses button 1 at tick 0, and DOS probe `a2-end2` shows Jill jumping on
//! the first macro tick; the walk left recorded at tick 78 and the final
//! jump at tick 218 line up with the probe the same way.

/// One recorded input change, applied at `tick` (ticks since playback
/// began). `None` fields keep their previous value.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MacEvent {
    /// Tick at which the change applies.
    pub tick: u32,
    /// Horizontal axis: `-1` left, `0` centre, `1` right.
    pub x: Option<i8>,
    /// Vertical axis: `-1` up, `0` centre, `1` down.
    pub y: Option<i8>,
    /// Button 1 (jump) held.
    pub button1: Option<bool>,
    /// Button 2 (fire) held.
    pub button2: Option<bool>,
    /// Raw key value (`0` = none).
    pub key: Option<u8>,
}

/// A parsed macro: its input changes in tick order.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MacFile {
    /// Input changes, sorted by tick.
    events: Vec<MacEvent>,
}

impl MacFile {
    /// Parses a macro from its raw bytes. A record cut short at the end of the
    /// file ends the macro there.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let mut events = Vec::new();
        let mut at = 0usize;
        let mut tick = 0u32;
        let mut next = || {
            let byte = bytes.get(at).copied();
            at += 1;
            byte
        };
        'records: while let Some(flags) = next() {
            let mut event = MacEvent {
                tick,
                ..MacEvent::default()
            };
            for bit in 0..5 {
                if flags & (1 << bit) == 0 {
                    continue;
                }
                let Some(value) = next() else {
                    break 'records;
                };
                match bit {
                    0 => event.x = Some(value as i8),
                    1 => event.y = Some(value as i8),
                    2 => event.button1 = Some(value != 0),
                    3 => event.button2 = Some(value != 0),
                    _ => event.key = Some(value),
                }
            }
            events.push(event);
            let Some(low) = next() else {
                break;
            };
            tick = if low < 0x80 {
                u32::from(low)
            } else {
                let Some(high) = next() else {
                    break;
                };
                u32::from(low & 0x7F) | (u32::from(high) << 7)
            };
        }
        Self { events }
    }

    /// Returns the input changes in tick order.
    pub fn events(&self) -> &[MacEvent] {
        &self.events
    }

    /// Returns the tick of the last input change (`0` for an empty macro).
    pub fn end_tick(&self) -> u32 {
        self.events.last().map_or(0, |event| event.tick)
    }
}

#[cfg(test)]
mod tests {
    use super::{MacEvent, MacFile};

    /// Unit under test: [`MacFile::from_bytes`] on the first records of
    /// Episode 2's `END2.MAC` plus a two-byte time.
    ///
    /// Invariants asserted: the first record applies at tick 0, each record's
    /// trailing time dates the next one, a time byte of `0x80` or more takes a
    /// second byte for bits 7 and up, and a final record without a time
    /// still counts.
    #[test]
    fn records_carry_the_time_of_the_next_record() {
        let bytes = [0x04, 0x01, 0x01, 0x04, 0x00, 0xDF, 0x05, 0x02, 0xFF];
        let mac = MacFile::from_bytes(&bytes);
        assert_eq!(
            mac.events(),
            [
                MacEvent { tick: 0, button1: Some(true), ..MacEvent::default() },
                MacEvent { tick: 1, button1: Some(false), ..MacEvent::default() },
                MacEvent { tick: 735, y: Some(-1), ..MacEvent::default() },
            ]
        );
        assert_eq!(mac.end_tick(), 735);
    }

    /// Unit under test: [`MacFile::from_bytes`] on the shipped `END2.MAC`
    /// (Episode 2 data, `JILL_TEST_EP2_DATA`).
    ///
    /// Invariants asserted: it walks left at tick 78, right at tick 90 and
    /// makes its final jump at tick 218, released at tick 219 (DOS probe
    /// `a2-end2`).
    #[test]
    fn end2_mac_matches_the_dos_ending_walk() {
        let Some(dir) = std::env::var_os("JILL_TEST_EP2_DATA") else { return };
        let bytes = std::fs::read(std::path::Path::new(&dir).join("END2.MAC")).unwrap();
        let mac = MacFile::from_bytes(&bytes);
        let at = |tick| mac.events().iter().find(|event| event.tick == tick).copied();
        assert_eq!(at(78).and_then(|event| event.x), Some(-1));
        assert_eq!(at(90).and_then(|event| event.x), Some(1));
        assert_eq!(at(218).and_then(|event| event.button1), Some(true));
        assert_eq!(at(219).and_then(|event| event.button1), Some(false));
        assert_eq!(mac.end_tick(), 219);
    }
}
