//! Works out which lines of a shader count.
//!
//! The D3D compiler has a preprocessor of its own. This one runs before it, because `uniform`, `varying` and the like
//! have to be found and replaced, and which of them count depends on the `#if` around them. It takes out comments,
//! brings in the files from `#include` and drops the lines that do not count. Lines with `#define` stay, so the
//! compiler can put the macros in place.

use crate::Result;
use std::collections::{HashMap, HashSet};

/// Finds the file that an `#include` or a `#require` asks for.
pub type Find<'a> = &'a dyn Fn(&str) -> Option<String>;

pub struct Preprocessor<'a> {
    defines: HashMap<String, String>,
    include: Find<'a>,
    require: Find<'a>,
    included: HashSet<String>,
    output: String,
}

impl<'a> Preprocessor<'a> {
    pub fn new(defines: &[(String, i32)], include: Find<'a>, require: Find<'a>) -> Self {
        let defines = defines.iter().map(|(name, value)| (name.clone(), value.to_string())).collect();
        Self { defines, include, require, included: HashSet::new(), output: String::new() }
    }

    /// Returns the lines that count, and the names that are defined at the end.
    pub fn run(mut self, source: &str) -> Result<(String, HashMap<String, String>)> {
        self.file(source, 0)?;
        Ok((self.output, self.defines))
    }

    fn file(&mut self, source: &str, depth: usize) -> Result<()> {
        if depth > 16 {
            return Err("the files of the shader include each other in a circle".to_owned());
        }
        let source = without_comments(source);
        // For each open #if: whether its lines count now, whether one of its branches has counted, and whether the
        // lines around it count.
        let mut open: Vec<(bool, bool, bool)> = Vec::new();
        let mut lines = source.lines();
        while let Some(line) = lines.next() {
            let counts = open.last().is_none_or(|&(now, ..)| now);
            let Some(directive) = line.trim_start().strip_prefix('#') else {
                if counts {
                    self.output.push_str(line);
                    self.output.push('\n');
                }
                continue;
            };
            let mut directive = directive.trim().to_owned();
            while directive.ends_with('\\') {
                directive.pop();
                directive.push(' ');
                directive.push_str(lines.next().unwrap_or_default().trim_end());
            }
            let (word, rest) = split_word(&directive);
            match word {
                "if" | "ifdef" | "ifndef" => {
                    let now = counts && self.holds(word, rest)?;
                    open.push((now, now, counts));
                }
                // Some shaders in the Workshop have an #endif too many, which does no harm.
                "elif" | "else" | "endif" if open.is_empty() => {}
                "elif" => {
                    let &mut (ref mut now, ref mut done, around) = open.last_mut().expect("there is an #if");
                    *now = false;
                    if around && !*done {
                        let holds = Condition::evaluate(rest, &self.defines)?;
                        (*now, *done) = (holds, holds);
                    }
                }
                "else" => {
                    let (now, done, around) = open.last_mut().expect("there is an #if");
                    *now = *around && !*done;
                    *done = true;
                }
                "endif" => drop(open.pop()),
                _ if !counts => {}
                "include" => {
                    let name = rest.trim_matches(['"', '<', '>', ' ']).to_owned();
                    if self.included.insert(name.clone()) {
                        let file = (self.include)(&name).ok_or_else(|| format!("{name} is missing"))?;
                        self.file(&file, depth + 1)?;
                    }
                }
                "require" => {
                    let code = (self.require)(rest).ok_or_else(|| format!("#require {rest} is not known"))?;
                    self.file(&code, depth + 1)?;
                }
                "define" | "undef" => {
                    let (name, value) = split_word(rest);
                    if word == "undef" {
                        self.defines.remove(name);
                    } else if !value.starts_with('(') || rest[name.len()..].starts_with(char::is_whitespace) {
                        self.defines.insert(name.to_owned(), value.to_owned());
                    }
                    self.output.push('#');
                    self.output.push_str(&directive);
                    self.output.push('\n');
                }
                // #pragma, #extension and #version mean nothing to the D3D compiler.
                _ => {}
            }
        }
        if open.is_empty() { Ok(()) } else { Err("#if without #endif".to_owned()) }
    }

    fn holds(&self, word: &str, rest: &str) -> Result<bool> {
        match word {
            "ifdef" => Ok(self.defines.contains_key(split_word(rest).0)),
            "ifndef" => Ok(!self.defines.contains_key(split_word(rest).0)),
            _ => Condition::evaluate(rest, &self.defines),
        }
    }
}

/// Splits off the name at the start. The rest comes without the spaces in front of it.
fn split_word(text: &str) -> (&str, &str) {
    let text = text.trim();
    let end = text.find(|letter: char| !letter.is_alphanumeric() && letter != '_').unwrap_or(text.len());
    (&text[..end], text[end..].trim())
}

fn without_comments(source: &str) -> String {
    let mut output = String::with_capacity(source.len());
    let mut rest = source;
    while let Some(at) = rest.find('/') {
        output.push_str(&rest[..at]);
        rest = &rest[at..];
        if rest.starts_with("//") {
            rest = &rest[rest.find('\n').unwrap_or(rest.len())..];
        } else if rest.starts_with("/*") {
            let end = rest.find("*/").map_or(rest.len(), |end| end + 2);
            // The line numbers in messages of the compiler stay useful this way.
            output.extend(rest[..end].chars().filter(|&letter| letter == '\n'));
            output.push(' ');
            rest = &rest[end..];
        } else {
            output.push('/');
            rest = &rest[1..];
        }
    }
    output.push_str(rest);
    output
}

/// The value of a number or a name in an `#if` or in the size of an array.
pub fn number(text: &str, defines: &HashMap<String, String>) -> Result<i64> {
    let mut condition = Condition { rest: text.trim(), defines, depth: 0 };
    let value = condition.binary(0)?;
    if condition.rest.is_empty() { Ok(value) } else { Err(format!("cannot make sense of {text:?}")) }
}

struct Condition<'a> {
    rest: &'a str,
    defines: &'a HashMap<String, String>,
    depth: usize,
}

/// The operators with two sides, the ones that bind least first.
const OPERATORS: [&[&str]; 10] = [
    &["||"],
    &["&&"],
    &["|"],
    &["^"],
    &["&"],
    &["==", "!="],
    &["<=", ">=", "<", ">"],
    &["<<", ">>"],
    &["+", "-"],
    &["*", "/", "%"],
];

impl<'a> Condition<'a> {
    fn evaluate(text: &str, defines: &HashMap<String, String>) -> Result<bool> {
        number(text, defines).map(|value| value != 0)
    }

    fn take(&mut self, token: &str) -> bool {
        let taken = self.rest.strip_prefix(token);
        self.rest = taken.unwrap_or(self.rest).trim_start();
        taken.is_some()
    }

    fn operator(&mut self, level: usize) -> Option<&'static str> {
        let found = OPERATORS[level].iter().find(|operator| self.rest.starts_with(**operator))?;
        // "&" and "|" also start "&&" and "||", and "<" starts "<<".
        let longer = self.rest[found.len()..].starts_with(['&', '|', '<', '>', '=']);
        if longer && found.len() == 1 {
            return None;
        }
        self.take(found);
        Some(found)
    }

    fn binary(&mut self, level: usize) -> Result<i64> {
        if level == OPERATORS.len() {
            return self.single();
        }
        let mut left = self.binary(level + 1)?;
        while let Some(operator) = self.operator(level) {
            let right = self.binary(level + 1)?;
            left = match operator {
                "||" => (left != 0 || right != 0).into(),
                "&&" => (left != 0 && right != 0).into(),
                "|" => left | right,
                "^" => left ^ right,
                "&" => left & right,
                "==" => (left == right).into(),
                "!=" => (left != right).into(),
                "<=" => (left <= right).into(),
                ">=" => (left >= right).into(),
                "<" => (left < right).into(),
                ">" => (left > right).into(),
                "<<" => left.wrapping_shl(right as u32),
                ">>" => left.wrapping_shr(right as u32),
                "+" => left.wrapping_add(right),
                "-" => left.wrapping_sub(right),
                "*" => left.wrapping_mul(right),
                "/" => left.checked_div(right).ok_or("a condition divides by zero")?,
                _ => left.checked_rem(right).ok_or("a condition divides by zero")?,
            };
        }
        Ok(left)
    }

    fn single(&mut self) -> Result<i64> {
        self.depth += 1;
        if self.depth > 256 {
            return Err("a condition is too deep".to_owned());
        }
        if self.take("!") {
            return self.single().map(|value| (value == 0).into());
        }
        if self.take("-") {
            return self.single().map(i64::wrapping_neg);
        }
        if self.take("+") {
            return self.single();
        }
        if self.take("(") {
            let value = self.binary(0)?;
            return if self.take(")") { Ok(value) } else { Err("a condition has no closing bracket".to_owned()) };
        }
        let (word, _) = split_word(self.rest);
        if word.is_empty() {
            return Err(format!("cannot make sense of the condition at {:?}", self.rest));
        }
        self.rest = self.rest[word.len()..].trim_start();
        if word == "defined" {
            let bracket = self.take("(");
            let (name, _) = split_word(self.rest);
            self.rest = self.rest[name.len()..].trim_start();
            if bracket {
                self.take(")");
            }
            return Ok(self.defines.contains_key(name).into());
        }
        if word.starts_with(|letter: char| letter.is_ascii_digit()) {
            // A fraction counts as its whole part.
            if self.rest.starts_with('.') {
                self.rest =
                    self.rest[1..].trim_start_matches(|letter: char| letter.is_ascii_alphanumeric()).trim_start();
            }
            let digits = word.trim_end_matches(['u', 'U', 'l', 'L', 'f', 'F']);
            let value = digits.strip_prefix("0x").map_or_else(|| digits.parse(), |hex| i64::from_str_radix(hex, 16));
            return value.map_err(|_| format!("{word} is not a number"));
        }
        // A name that is not defined counts as zero, and a macro as what it stands for.
        match self.defines.get(word) {
            Some(value) if value.is_empty() => Ok(0),
            Some(value) => {
                let mut inner = Condition { rest: value.trim(), defines: self.defines, depth: self.depth };
                inner.binary(0)
            }
            None => Ok(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(source: &str, defines: &[(&str, i32)]) -> Result<String> {
        let defines: Vec<_> = defines.iter().map(|&(name, value)| (name.to_owned(), value)).collect();
        let include = |name: &str| (name == "common.h").then(|| "float common;\n".to_owned());
        let require = |name: &str| (name == "LightingV1").then(|| "float light;".to_owned());
        let (text, _) = Preprocessor::new(&defines, &include, &require).run(source)?;
        Ok(text.split_whitespace().collect::<Vec<_>>().join(" "))
    }

    fn holds(condition: &str) -> bool {
        let defines = [("A", "1"), ("B", "0"), ("C", "7"), ("D", "C"), ("E", "")];
        let defines = defines.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect();
        Condition::evaluate(condition, &defines).unwrap()
    }

    #[test]
    fn evaluates_conditions() {
        for condition in
            ["A", "!B", "A && !B", "B || C == 7", "D == 7", "(A || B) && C >= 7", "defined(A) && !defined(X)"]
        {
            assert!(holds(condition), "{condition}");
        }
        for condition in
            ["B", "X", "E", "A && B", "!(A && C > 2)", "C < 7", "C != 7", "defined X", "-1 + 1", "A == 1 && B == 1"]
        {
            assert!(!holds(condition), "{condition}");
        }
        assert!(holds("C >= 3u && C <= 0x10"));
        assert!(Condition::evaluate("1 / 0", &HashMap::new()).is_err());
        assert!(Condition::evaluate("(1", &HashMap::new()).is_err());
    }

    #[test]
    fn keeps_the_lines_that_count() {
        let source = "#if A == 1\none;\n#elif A == 2\ntwo;\n#else\nother;\n#endif\n";
        assert_eq!(run(source, &[("A", 1)]).unwrap(), "one;");
        assert_eq!(run(source, &[("A", 2)]).unwrap(), "two;");
        assert_eq!(run(source, &[]).unwrap(), "other;");
        let nested = "#if A\n#if B\nab;\n#else\na;\n#endif\n#else\n#if B\nb;\n#else\nnone;\n#endif\n#endif";
        assert_eq!(run(nested, &[("A", 1)]).unwrap(), "a;");
        assert_eq!(run(nested, &[("B", 1)]).unwrap(), "b;");
        assert_eq!(run(nested, &[]).unwrap(), "none;");
        assert!(run("#if A\n", &[]).is_err());
        assert_eq!(run("a;\n#endif\nb;", &[]).unwrap(), "a; b;");
    }

    #[test]
    fn brings_in_files_once() {
        assert_eq!(run("#include \"common.h\"\n#include \"common.h\"\nx;", &[]).unwrap(), "float common; x;");
        assert_eq!(run("#require LightingV1\n", &[]).unwrap(), "float light;");
        assert!(run("#include \"other.h\"\n", &[]).is_err());
        assert_eq!(run("#if A\n#include \"other.h\"\n#endif\nx;", &[]).unwrap(), "x;");
    }

    #[test]
    fn follows_definitions() {
        assert_eq!(run("#define N 3\n#if N > 2\nx;\n#endif", &[]).unwrap(), "#define N 3 x;");
        assert_eq!(run("#undef A\n#ifdef A\nx;\n#endif", &[("A", 1)]).unwrap(), "#undef A");
        // A macro with arguments is no number, but it is for the compiler.
        assert_eq!(run("#define F(x) (x)\nF(1);", &[]).unwrap(), "#define F(x) (x) F(1);");
        assert_eq!(run("#define L a \\\n b\nL;", &[]).unwrap(), "#define L a b L;");
    }

    #[test]
    fn takes_out_comments() {
        assert_eq!(run("a; // #if X\nb; /* #if Y\n */ c / d;", &[]).unwrap(), "a; b; c / d;");
    }
}
