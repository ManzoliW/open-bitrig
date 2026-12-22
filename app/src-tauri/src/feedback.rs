//! Haptic feedback for explicit, user-initiated interactions only.

#[tauri::command]
pub(crate) fn haptic_feedback(app: tauri::AppHandle, kind: &str) -> Result<(), String> {
    if !matches!(kind, "selection" | "confirm") {
        return Err("Unknown haptic feedback.".into());
    }
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::{
            NSHapticFeedbackManager, NSHapticFeedbackPattern, NSHapticFeedbackPerformanceTime,
            NSHapticFeedbackPerformer,
        };
        let pattern = if kind == "selection" {
            NSHapticFeedbackPattern::Alignment
        } else {
            NSHapticFeedbackPattern::Generic
        };
        app.run_on_main_thread(move || {
            NSHapticFeedbackManager::defaultPerformer().performFeedbackPattern_performanceTime(
                pattern,
                NSHapticFeedbackPerformanceTime::Default,
            );
        })
        .map_err(|_| "Could not request haptic feedback.".to_string())?;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
    Ok(())
}
