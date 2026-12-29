//! Pure internal preview transitions for A8 proposal check adoption.
use super::*;

const PROPOSAL_CHECK: &str = "单列没有官方依据的优惠。";
const PROPOSAL_CHECK_STEM: &str = "单列没有官方依据的优惠";

fn restricted_proposal_check() -> Content {
    Content::Method {
        title: "招商方案交稿检查".into(),
        inputs: Vec::new(),
        steps: vec![
            "交稿前核对招商方案里的优惠出处。".into(),
            "有官方依据的优惠保留出处，没有官方依据的优惠单列待核实。".into(),
        ],
        checklist: vec![PROPOSAL_CHECK.into()],
        context_refs: Vec::new(),
        capability_lock_refs: Vec::new(),
    }
}

fn has_proposal_check(steps: &[String], checklist: &[String]) -> bool {
    steps
        .iter()
        .chain(checklist.iter())
        .any(|line| line.contains(PROPOSAL_CHECK_STEM))
}

impl Book {
    /// Return a new `Book` previewing the A8 proposal check revision without mutating `self`.
    pub(crate) fn with_proposal_check(
        &self,
        id: Uuid,
        expected_revision: u32,
        now_ms: u64,
    ) -> Result<Self> {
        if id.is_nil() || now_ms == 0 {
            return Err(Invalid);
        }
        let content = if expected_revision == 0 {
            if self.items.contains_key(&id) {
                return Err(Stale);
            }
            restricted_proposal_check()
        } else {
            let Some(history) = self.items.get(&id) else {
                return Err(Stale);
            };
            if history.len() != expected_revision as usize {
                return Err(Stale);
            }
            let row = self.get(id, expected_revision)?;
            let Content::Method {
                title,
                inputs,
                steps,
                checklist,
                context_refs,
                capability_lock_refs,
            } = &row.content
            else {
                return Err(Invalid);
            };
            if row.portable_needs().any() || row.binding.is_some() {
                return Err(Unsafe);
            }
            if has_proposal_check(steps, checklist) {
                return Err(Invalid);
            }
            let mut next_checklist = checklist.clone();
            next_checklist.push(PROPOSAL_CHECK.into());
            Content::Method {
                title: title.clone(),
                inputs: inputs.clone(),
                steps: steps.clone(),
                checklist: next_checklist,
                context_refs: context_refs.clone(),
                capability_lock_refs: capability_lock_refs.clone(),
            }
        };
        let mut next = self.clone();
        next.apply(
            Change::Save {
                id,
                expected_revision,
                content,
            },
            now_ms,
        )?;
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proposed_step_preserves_each_previous_revision_and_rejects_duplicate_or_stale_edits() {
        let id = Uuid::new_v4();
        let mut book = Book::default();
        let mut content = restricted_proposal_check();
        if let Content::Method {
            steps, checklist, ..
        } = &mut content
        {
            *steps = vec!["先核对场地面积。".into()];
            *checklist = vec!["保留我的原始报价。".into()];
        }
        book.apply(
            Change::Save {
                id,
                expected_revision: 0,
                content,
            },
            1,
        )
        .unwrap();
        let next = book.with_proposal_check(id, 1, 2).unwrap();
        let preview = |b: &Book, rev| b.preview(id, rev, &BTreeMap::new(), false).unwrap().text;
        assert_eq!(preview(&book, 1), preview(&next, 1));
        let revised = preview(&next, 2);
        assert!(revised.contains("先核对场地面积。") && revised.contains("保留我的原始报价。"));
        assert_eq!(revised.matches(PROPOSAL_CHECK).count(), 1);
        assert_eq!(next.with_proposal_check(id, 1, 3).err(), Some(Stale));
        assert_eq!(next.with_proposal_check(id, 2, 3).err(), Some(Invalid));
    }
}
