//! Only exact delimiter lines grant ownership. Markdown and HTML examples
//! may contain identical bytes; ambiguity must stop the operation.

pub(super) fn reserved(line: &[u8]) -> bool {
    // Fold punctuation, spacing, case and invisible UTF-8 separators for
    // rejection only. Never use the folded form to locate a writable span.
    let key: Vec<_> = line
        .iter()
        .filter(|b| b.is_ascii_alphanumeric())
        .map(u8::to_ascii_lowercase)
        .collect();
    let has = |token: &[u8]| key.windows(token.len()).any(|part| part == token);
    let comment = line.contains(&b'<') || line.ends_with(b"-->");
    (comment && has(b"fuyupersona"))
        || (has(b"fyagentmanaged")
            && (comment || line.contains(&b':') || has(b"managedstart") || has(b"managedend")))
        || (comment
            && (has(b"managedstart")
                || has(b"managedend")
                || (has(b"fyagent") && (line.contains(&b':') || has(b"start") || has(b"end")))))
}

#[derive(Default)]
pub(super) enum Literal {
    #[default]
    Plain,
    Fence(u8, usize),
    Raw(&'static [u8]),
}

fn raw_opener(text: &[u8]) -> Option<(usize, &'static [u8])> {
    const PAIRS: &[(&[u8], &[u8])] = &[
        (b"<!--", b"-->"),
        (b"<![CDATA[", b"]]>"),
        (b"<?", b"?>"),
        (b"<pre", b"</pre>"),
        (b"<code", b"</code>"),
        (b"<script", b"</script>"),
        (b"<style", b"</style>"),
        (b"<textarea", b"</textarea>"),
    ];
    PAIRS.iter().find_map(|&(open, end)| {
        let head = text.get(..open.len())?;
        if !head.eq_ignore_ascii_case(open) {
            return None;
        }
        if end.starts_with(b"</")
            && text
                .get(open.len())
                .is_some_and(|b| !b.is_ascii_whitespace() && *b != b'>')
        {
            return None;
        }
        Some((open.len(), end))
    })
}

impl Literal {
    pub(super) fn plain(&self) -> bool {
        matches!(self, Self::Plain)
    }

    pub(super) fn observe(&mut self, mut line: &[u8]) {
        let start = line.trim_ascii_start();
        if let Self::Fence(mark, width) = *self {
            let count = start.iter().take_while(|&&b| b == mark).count();
            if count >= width && start[count..].trim_ascii().is_empty() {
                *self = Self::Plain;
            }
            return;
        }
        if self.plain() {
            if let Some(&mark @ (b'~' | b'\x60')) = start.first() {
                let width = start.iter().take_while(|&&b| b == mark).count();
                if width >= 3 {
                    *self = Self::Fence(mark, width);
                    return;
                }
            }
        }
        while !line.is_empty() {
            if let Self::Raw(end) = *self {
                let Some(at) = line
                    .windows(end.len())
                    .position(|s| s.eq_ignore_ascii_case(end))
                else {
                    return;
                };
                *self = Self::Plain;
                line = &line[at + end.len()..];
            } else {
                let Some(at) = line.iter().position(|&b| b == b'<') else {
                    return;
                };
                line = &line[at..];
                if let Some((len, end)) = raw_opener(line) {
                    *self = Self::Raw(end);
                    line = &line[len..];
                } else {
                    line = &line[1..];
                }
            }
        }
    }
}
