use utoipa::OpenApi;

use super::ApiDocProvider;
use crate::routes::notifications;

#[derive(OpenApi)]
#[openapi(
    paths(
        notifications::list_notifications,
        notifications::mark_notification_read,
        notifications::mark_all_notifications_read,
        notifications::get_notification_preferences,
        notifications::update_notification_preferences,
    ),
    components(schemas(
        notifications::NotificationQuery,
        notifications::NotificationItem,
        notifications::NotificationListResponse,
        notifications::NotificationPreferencesDto,
    )),
    tags((name = "notifications", description = "User notification APIs"))
)]
pub struct NotificationsApiDoc;

impl ApiDocProvider for NotificationsApiDoc {
    fn as_openapi(&self) -> utoipa::openapi::OpenApi {
        Self::openapi()
    }

    fn get_name(&self) -> &'static str {
        "NotificationsApiDoc"
    }
}
