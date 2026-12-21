//! Questions that a model asks the user, with answers to choose from, and what the user answers.

use super::own::MAX_ARGS;
use serde::{Deserialize, Serialize};

/// Most questions at once, and most answers to choose from in each.
pub const MOST: usize = 4;
/// Longest text that the user can write to one question, in bytes.
pub const TEXT: usize = 2000;

#[derive(Deserialize)]
pub struct Questions { questions: Vec<Question> }
#[derive(Deserialize)]
struct Question { question: String, header: Option<String>, options: Vec<Choice>, multiple: Option<bool> }
#[derive(Deserialize)]
struct Choice { label: String, description: Option<String> }

/// The user's answer to one question: the numbers of the chosen answers, and what they wrote themselves.
#[derive(Deserialize, Serialize, Default, Clone, Debug, PartialEq)]
pub struct Said { #[serde(default)] pub chosen: Vec<usize>, #[serde(default)] pub text: String }

/// The questions in the arguments of a call, if they keep to the rules.
pub fn parse(args: &str) -> Option<Questions> {
    let q = serde_json::from_str::<Questions>(args).ok().filter(|_| args.len() <= MAX_ARGS)?;
    let short = |s: &str, max: usize| !s.trim().is_empty() && s.len() <= max;
    let good = (1..=MOST).contains(&q.questions.len()) && q.questions.iter().all(|q| short(&q.question, 1000) && q.header.as_ref().is_none_or(|h| h.len() <= 100)
        && (2..=MOST).contains(&q.options.len()) && q.options.iter().all(|o| short(&o.label, 200) && o.description.as_ref().is_none_or(|d| d.len() <= 1000)));
    good.then_some(q)
}

/// Whether what the browser sent can be answers at all.
pub fn fits(said: &[Said]) -> bool { said.len() <= MOST && said.iter().all(|s| s.chosen.len() <= MOST && s.chosen.iter().all(|c| *c < MOST) && s.text.len() <= TEXT) }

impl Questions {
    /// What the model reads: every question with what the user chose and wrote.
    pub fn result(&self, said: &[Said]) -> String {
        let mut out = String::from("The user answered:");
        for (n, q) in self.questions.iter().enumerate() {
            out += &format!("\n\n{}. {}", n + 1, q.question.trim());
            let s = said.get(n).cloned().unwrap_or_default();
            let mut chosen: Vec<&str> = s.chosen.iter().filter_map(|c| q.options.get(*c)).map(|o| o.label.trim()).collect();
            chosen.dedup();
            if q.multiple != Some(true) { chosen.truncate(1) }
            if !chosen.is_empty() { out += &format!("\nChosen: {}", chosen.join("; ")) }
            if !s.text.trim().is_empty() { out += &format!("\nIn their own words: {}", s.text.trim()) }
            if chosen.is_empty() && s.text.trim().is_empty() { out += "\nNo answer." }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TWO: &str = r#"{"questions":[{"question":"Which color?","header":"Color","options":[{"label":"Red"},{"label":"Blue","description":"Like the sea"}]},{"question":"Which sizes?","options":[{"label":"S"},{"label":"M"},{"label":"L"}],"multiple":true}]}"#;

    #[test]
    fn questions_keep_to_the_rules() {
        assert!(parse(TWO).is_some());
        assert!(parse(r#"{"questions":[{"question":"Q","header":null,"options":[{"label":"a","description":null},{"label":"b"}],"multiple":null}]}"#).is_some(), "some models send null");
        for bad in [r#"{"questions":[]}"#, r#"{"questions":[{"question":"Q","options":[{"label":"a"}]}]}"#, r#"{"questions":[{"question":" ","options":[{"label":"a"},{"label":"b"}]}]}"#,
            r#"{"questions":[{"question":"Q","options":[{"label":"a"},{"label":"b"},{"label":"c"},{"label":"d"},{"label":"e"}]}]}"#, r#"{"questions":[{"question":"Q","options":[{"label":""},{"label":"b"}]}]}"#, "{", r#"{"questions":"Q"}"#] {
            assert!(parse(bad).is_none(), "{bad}");
        }
        let five = format!(r#"{{"questions":[{}]}}"#, [r#"{"question":"Q","options":[{"label":"a"},{"label":"b"}]}"#; 5].join(","));
        assert!(parse(&five).is_none(), "at most four questions");
    }

    #[test]
    fn answers_become_text() {
        let q = parse(TWO).unwrap();
        let said = [Said { chosen: vec![1, 0], text: String::new() }, Said { chosen: vec![0, 2, 3], text: " only cotton ".into() }];
        assert_eq!(q.result(&said), "The user answered:\n\n1. Which color?\nChosen: Blue\n\n2. Which sizes?\nChosen: S; L\nIn their own words: only cotton");
        assert!(q.result(&[]).ends_with("2. Which sizes?\nNo answer."));
        assert!(fits(&said) && !fits(&[Said { chosen: vec![4], text: String::new() }]) && !fits(&[Said { chosen: vec![], text: "x".repeat(TEXT + 1) }]));
    }
}
