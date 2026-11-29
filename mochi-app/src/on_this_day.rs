//! The On This Day view (ADR 0038): images taken on one calendar day, by year.

use tauri::State;

use crate::ipc::{DayInYearDto, OnThisDayDto};
use crate::shell::{AppState, CommandResult, read};

/// Days in `month` of a leap year, so 29 February is a valid choice.
fn days_in_month(month: u32) -> Option<u32> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => Some(29),
        _ => None,
    }
}

/// Images taken on `month`-`day` in every year, newest year first.
#[tauri::command]
pub async fn on_this_day(
    state: State<'_, AppState>,
    month: u32,
    day: u32,
) -> CommandResult<OnThisDayDto> {
    if !days_in_month(month).is_some_and(|days| (1..=days).contains(&day)) {
        return Err("That day does not exist.".to_owned());
    }
    let years = read(&state, move |reader| reader.on_this_day(month, day)).await?;
    Ok(OnThisDayDto {
        month,
        day,
        years: years
            .into_iter()
            .map(|year| DayInYearDto {
                year: year.year,
                asset_ids: year.asset_ids.iter().map(ToString::to_string).collect(),
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::days_in_month;

    #[test]
    fn only_real_days_are_accepted() {
        assert_eq!(days_in_month(2), Some(29));
        assert_eq!(days_in_month(4), Some(30));
        assert_eq!(days_in_month(12), Some(31));
        assert_eq!(days_in_month(0), None);
        assert_eq!(days_in_month(13), None);
    }
}
