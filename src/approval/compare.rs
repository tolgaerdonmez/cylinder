//! The comparison of the six words when a device is paired: the one human check that keeps
//! someone else's device off the roster.
//!
//! A prompt that names the right words can be confirmed without a look at the device, so the
//! prompt is a question instead. The owner is asked several times, each time with other words; one
//! set is the device's and the others are random. Only a look at the device tells which to confirm.
//!
//! - It is asked with the macOS prompt and not with a dialog of cy's own, because a program of the
//!   same user can click a dialog, but not answer that prompt.
//! - The first set is always wrong: whoever confirms at once adds nothing.
//! - Nothing that is printed, logged or returned as an error says which words are the device's,
//!   else they would be compared with this machine and not with the device. For the same reason a
//!   [`Question`] has no `Debug` form.
//!
//! What is left: an owner who cancels once and then confirms without a look is right half the time.

use std::io::{BufRead, Write};
use std::time::Duration;

use cylinder_approval::pairing::word_list;

use crate::output::{CyError, CyResult};

/// How long one prompt waits: long enough to fetch the device and read it.
pub const PROMPT: Duration = Duration::from_mins(3);
/// How often the macOS prompt asks.
const PROMPTS: usize = 3;
/// How many lines a terminal offers.
const LINES: usize = 4;
/// How often a terminal asks again for an answer that is no number.
const TRIES: usize = 3;

type Words = [&'static str; 6];

/// What the owner is asked about a device that claimed an offer.
pub struct Question {
    what: String,
    more: String,
    right: Words,
    ends_at: i64,
}

/// What the owner answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer<T> {
    /// The words of the device.
    Right(T),
    /// Words that are not the device's.
    Wrong,
    /// None of them.
    None,
}

impl Question {
    /// Asks about a device whose keys give the words `right`. `what` says what a yes does and
    /// `more` what else the owner must know; at `ends_at` (Unix milliseconds) the offer is over.
    #[must_use]
    pub fn new(what: String, more: String, right: Words, ends_at: i64) -> Self {
        Self {
            what,
            more,
            right,
            ends_at,
        }
    }

    /// The question without any words, for an owner who left the comparison to whoever runs the
    /// command.
    #[must_use]
    pub fn without_words(&self) -> String {
        format!("{} without comparing its words{}", self.what, self.more)
    }

    /// How long a prompt may stay open at `now`; `None` when the offer is over.
    #[must_use]
    pub fn time_left(&self, now: i64) -> Option<Duration> {
        let left = u64::try_from(self.ends_at.saturating_sub(now)).ok()?;
        (left > 0).then(|| PROMPT.min(Duration::from_millis(left)))
    }

    /// Asks with one prompt after the other. `confirm` shows a prompt: `Ok(None)` is a no, and an
    /// error ends the pairing.
    ///
    /// # Errors
    ///
    /// What `confirm` fails with, or no randomness.
    pub fn in_turn<T>(
        &self,
        mut confirm: impl FnMut(&str) -> CyResult<Option<T>>,
    ) -> CyResult<Answer<T>> {
        // The second or the third, never the first.
        let place = 1 + random(PROMPTS - 1)?;
        for (i, words) in self.sets(PROMPTS, place)?.iter().enumerate() {
            let text = format!(
                "{} with the words: {}{}. Confirm only if the device shows exactly these words. \
                 If it shows others, cancel and cy asks again: some words are wrong on purpose, so \
                 that you look at the device (question {} of up to {PROMPTS})",
                self.what,
                words.join(" "),
                self.more,
                i + 1,
            );
            if let Some(yes) = confirm(&text)? {
                return Ok(if i == place {
                    Answer::Right(yes)
                } else {
                    Answer::Wrong
                });
            }
        }
        Ok(Answer::None)
    }

    /// Asks with a list at a terminal, for an owner who confirms with a passphrase: whoever can
    /// type a number there still cannot type that.
    ///
    /// # Errors
    ///
    /// The terminal failed, or no randomness.
    pub fn in_list(&self, input: &mut impl BufRead, out: &mut impl Write) -> CyResult<Answer<()>> {
        let place = random(LINES)?;
        write!(
            out,
            "{}{}\n\nThe device shows six words now. Which line is the same?\nThree of the lines are \
             wrong on purpose, so that you look at the device.\n\n",
            self.what, self.more
        )
        .map_err(CyError::internal)?;
        for (i, words) in self.sets(LINES, place)?.iter().enumerate() {
            writeln!(out, "  {}  {}", i + 1, words.join(" ")).map_err(CyError::internal)?;
        }
        writeln!(out, "  0  none of them").map_err(CyError::internal)?;
        for _ in 0..TRIES {
            write!(out, "\nnumber: ").map_err(CyError::internal)?;
            out.flush().map_err(CyError::internal)?;
            let mut line = String::new();
            if input.read_line(&mut line).map_err(CyError::internal)? == 0 {
                break;
            }
            match line.trim().parse::<usize>() {
                Ok(0) => break,
                Ok(n) if n == place + 1 => return Ok(Answer::Right(())),
                Ok(n) if n <= LINES => return Ok(Answer::Wrong),
                _ => {}
            }
        }
        Ok(Answer::None)
    }

    /// `count` sets of words with the device's at `place`. No word is in two of them, so one look
    /// at any word tells them apart. Within a set a word may come twice, as it may in a device's,
    /// else a set with such a word would show that it is the right one.
    fn sets(&self, count: usize, place: usize) -> CyResult<Vec<Words>> {
        let list: Vec<&'static str> = word_list().collect();
        let mut sets = vec![self.right];
        while sets.len() < count {
            let mut words = [""; 6];
            for word in &mut words {
                *word = loop {
                    let candidate = list[random(list.len())?];
                    if !sets.iter().flatten().any(|used| *used == candidate) {
                        break candidate;
                    }
                };
            }
            sets.push(words);
        }
        sets.swap(0, place);
        Ok(sets)
    }
}

/// A random number below `n`, which is a power of two here, so that all are equally likely.
fn random(n: usize) -> CyResult<usize> {
    debug_assert!(n.is_power_of_two());
    let mut bytes = [0u8; 4];
    getrandom::fill(&mut bytes).map_err(CyError::internal)?;
    let number = usize::try_from(u32::from_le_bytes(bytes)).map_err(CyError::internal)?;
    Ok(number % n)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    const RIGHT: Words = ["cushion", "fury", "foam", "depth", "pair", "traffic"];

    fn question() -> Question {
        Question::new("add it".to_owned(), "; more".to_owned(), RIGHT, 1_000_000)
    }

    fn words(text: &str) -> Vec<&str> {
        let rest = text.split("with the words: ").nth(1).unwrap();
        rest.split(';').next().unwrap().split(' ').collect()
    }

    #[test]
    fn the_first_prompt_is_always_wrong_and_the_right_one_moves() {
        let mut places = BTreeSet::new();
        for _ in 0..200 {
            let mut asked = Vec::new();
            let answer = question()
                .in_turn(|text| {
                    asked.push(text.to_owned());
                    Ok(None::<()>)
                })
                .unwrap();
            assert_eq!(answer, Answer::None);
            assert_eq!(asked.len(), 3);
            let sets: Vec<Vec<&str>> = asked.iter().map(|t| words(t)).collect();
            let place = sets.iter().position(|s| *s == RIGHT).unwrap();
            places.insert(place);
            for (i, set) in sets.iter().enumerate() {
                let others = sets[i + 1..].iter().flatten();
                assert!(others.clone().all(|w| !set.contains(w)), "{sets:?}");
            }
            for text in &asked {
                assert!(text.contains("wrong on purpose"), "{text}");
            }
        }
        assert_eq!(places, BTreeSet::from([1, 2]));
    }

    #[test]
    fn a_word_that_comes_twice_gives_nothing_away() {
        let twice = |set: &Words| set.iter().collect::<BTreeSet<_>>().len() < 6;
        let found = (0..2000).any(|_| question().sets(3, 0).unwrap()[1..].iter().any(twice));
        assert!(found, "wrong sets repeat a word as often as a device's do");
    }

    #[test]
    fn only_the_right_words_count() {
        for _ in 0..50 {
            // At once.
            assert_eq!(question().in_turn(|_| Ok(Some(()))).unwrap(), Answer::Wrong);
            // After a look, and then nothing more is asked.
            let mut asked = 0;
            let answer = question()
                .in_turn(|text| {
                    asked += 1;
                    Ok((words(text) == RIGHT).then_some(asked))
                })
                .unwrap();
            assert_eq!(answer, Answer::Right(asked));
        }
        let failed = question().in_turn(|_| Err::<Option<()>, _>(CyError::new("x", "no prompt")));
        assert_eq!(failed.unwrap_err().code, "x");
    }

    #[test]
    fn a_terminal_offers_a_list() {
        let ask = |answer: &dyn Fn(usize) -> String| {
            // The list is written before the answer is read, so the reader can look at it.
            struct Reader<'a>(&'a std::cell::RefCell<Vec<u8>>, &'a dyn Fn(usize) -> String);
            impl std::io::Read for Reader<'_> {
                fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                    unreachable!("read by line")
                }
            }
            impl BufRead for Reader<'_> {
                fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
                    unreachable!("read by line")
                }
                fn consume(&mut self, _: usize) {}
                fn read_line(&mut self, line: &mut String) -> std::io::Result<usize> {
                    let text = String::from_utf8(self.0.borrow().clone()).unwrap();
                    let place = text
                        .lines()
                        .find(|l| l.ends_with(&RIGHT.join(" ")))
                        .and_then(|l| l.trim().chars().next()?.to_digit(10))
                        .unwrap();
                    line.push_str(&(self.1)(usize::try_from(place).unwrap()));
                    Ok(line.len())
                }
            }
            struct Writer<'a>(&'a std::cell::RefCell<Vec<u8>>);
            impl Write for Writer<'_> {
                fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                    self.0.borrow_mut().extend_from_slice(bytes);
                    Ok(bytes.len())
                }
                fn flush(&mut self) -> std::io::Result<()> {
                    Ok(())
                }
            }
            let out = std::cell::RefCell::new(Vec::new());
            let answer = question()
                .in_list(&mut Reader(&out, answer), &mut Writer(&out))
                .unwrap();
            (answer, String::from_utf8(out.into_inner()).unwrap())
        };
        for _ in 0..20 {
            assert_eq!(ask(&|place| format!("{place}\n")).0, Answer::Right(()));
            assert_eq!(
                ask(&|place| format!("{}\n", place % 4 + 1)).0,
                Answer::Wrong
            );
        }
        let (answer, text) = ask(&|_| "0\n".to_owned());
        assert_eq!(answer, Answer::None);
        assert!(text.contains("wrong on purpose"), "{text}");
        // What is no line of the list is asked again, and is a no in the end.
        let (answer, text) = ask(&|_| "yes\n".to_owned());
        assert_eq!(answer, Answer::None);
        assert_eq!(text.matches("number: ").count(), 3);
    }

    #[test]
    fn a_prompt_never_outlives_the_offer() {
        let q = question();
        assert_eq!(q.time_left(0), Some(PROMPT));
        assert_eq!(q.time_left(990_000), Some(Duration::from_secs(10)));
        assert_eq!(q.time_left(1_000_000), None);
        assert_eq!(q.time_left(2_000_000), None);
    }
}
