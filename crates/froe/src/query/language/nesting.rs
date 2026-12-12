//! Recursion bounds over constructs that spend different stack per level
//! (`R-query-stack-depth`, QL §13.5).
//!
//! Oak's parsers recurse once per nested construct, and each construct
//! spends its own frames: the image answered SQL-2 parentheses far deeper
//! than nested functions. froe measures each construct's depth in the
//! image alone and bounds a mixed nesting by the stack those levels spend
//! together, linearly: `n` levels of a construct whose own bound is `b`
//! spend `n / b` of the stack. A statement nesting one construct only is
//! then answered exactly up to that construct's bound.

/// The stack a nesting has spent, as a share of the whole: each
/// construct's level costs `budget / bound`, where `budget` is the product
/// of the bounds, so the arithmetic is exact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Nesting<const N: usize> {
    /// Each construct's own bound, in levels.
    bounds: [usize; N],
}

/// The stack a nesting has spent so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Spent(u128);

impl<const N: usize> Nesting<N> {
    /// Constructs bounded at `bounds` levels each (each at least 1).
    pub(crate) const fn new(bounds: [usize; N]) -> Self {
        Self { bounds }
    }

    /// Construct `kind`'s own bound, in levels.
    pub(crate) const fn bound(&self, kind: usize) -> usize {
        self.bounds[kind]
    }

    /// The deepest any construct may nest: what a thread's stack is sized
    /// for.
    pub(crate) fn deepest(&self) -> usize {
        self.bounds.iter().copied().max().unwrap_or(0)
    }

    /// The whole stack: the product of the bounds.
    fn budget(&self) -> u128 {
        self.bounds
            .iter()
            .fold(1_u128, |product, &bound| product.saturating_mul(bound.max(1) as u128))
    }

    /// One level of construct `kind` more than `spent`, or `None` past the
    /// stack.
    pub(crate) fn enter(&self, spent: Spent, kind: usize) -> Option<Spent> {
        let budget = self.budget();
        let cost = budget / self.bounds[kind].max(1) as u128;
        let total = spent.0.checked_add(cost)?;
        (total <= budget).then_some(Spent(total))
    }

    /// `spent` one level of construct `kind` less.
    pub(crate) fn leave(&self, spent: Spent, kind: usize) -> Spent {
        let cost = self.budget() / self.bounds[kind].max(1) as u128;
        Spent(spent.0.saturating_sub(cost))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many levels of `kinds`, in turn, `nesting` takes.
    fn levels(nesting: &Nesting<3>, kinds: &[usize]) -> usize {
        let mut spent = Spent::default();
        let mut count = 0;
        for &kind in kinds.iter().cycle() {
            match nesting.enter(spent, kind) {
                Some(next) => spent = next,
                None => return count,
            }
            count += 1;
        }
        unreachable!()
    }

    #[test]
    fn each_construct_nests_exactly_to_its_own_bound() {
        let nesting = Nesting::new([1875, 1750, 775]);
        assert_eq!(levels(&nesting, &[0]), 1875);
        assert_eq!(levels(&nesting, &[1]), 1750);
        assert_eq!(levels(&nesting, &[2]), 775);
        assert_eq!(nesting.deepest(), 1875);
    }

    #[test]
    fn a_mixed_nesting_shares_the_stack() {
        let nesting = Nesting::new([1000, 500, 250]);
        // alternating 1000- and 250-bound levels: each pair spends 1/1000
        // + 1/250 = 5/1000, so 200 pairs fill the stack
        assert_eq!(levels(&nesting, &[0, 2]), 400);
        let mut spent = Spent::default();
        for _ in 0..250 {
            spent = nesting.enter(spent, 2).expect("within");
        }
        assert_eq!(nesting.enter(spent, 0), None);
        let spent = nesting.leave(spent, 2);
        assert!(nesting.enter(spent, 0).is_some());
    }
}
