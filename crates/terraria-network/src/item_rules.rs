// Common mining and construction resources with verified stack limits and passive stacking.
pub(super) fn stack_limit(item: i16) -> Option<i16> {
    matches!(item, 2 | 3 | 9 | 11..=14 | 133 | 176 | 530 | 538 | 664 | 699..=702 | 849)
        .then_some(9999)
}
