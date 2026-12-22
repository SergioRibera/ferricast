/// The columns of a table `width` px wide that fit: each column needs
/// `mins[i]` px, and the ones last in `priority` go first until the rest
/// fit. The first column in `priority` always stays. Indices come back
/// left to right.
#[must_use]
pub fn fitting_columns(mins: &[f32], priority: &[usize], width: f32) -> Vec<usize> {
    let mut used = 0.;
    let mut shown: Vec<usize> = Vec::with_capacity(mins.len());
    for &column in priority {
        let Some(min) = mins.get(column) else {
            continue;
        };
        used += min;
        if used > width && !shown.is_empty() {
            break;
        }
        shown.push(column);
    }
    shown.sort_unstable();
    shown
}

#[cfg(test)]
mod tests {
    use super::fitting_columns;

    #[test]
    fn columns_drop_by_priority_and_keep_their_order() {
        let mins = [100., 200., 100., 50.];
        let priority = [1, 0, 3, 2];
        assert_eq!(fitting_columns(&mins, &priority, 1000.), [0, 1, 2, 3]);
        assert_eq!(fitting_columns(&mins, &priority, 350.), [0, 1, 3]);
        assert_eq!(fitting_columns(&mins, &priority, 299.), [1]);
        assert_eq!(fitting_columns(&mins, &priority, 10.), [1]);
    }
}
