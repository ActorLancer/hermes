//! 全局 Panic 处理模块
//! 用于捕获并记录应用程序中未捕获的 panic，将 panic 信息结构化输出到日志系统

// 安装全局 panic 钩子，在应用 panic 时触发自定义处理逻辑
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|panic_info| {
        // 提取 Panic 信息
        let message = if let Some(payload) = panic_info.payload().downcast_ref::<&str>() {
            *payload
        } else if let Some(payload) = panic_info.payload().downcast_ref::<String>() {
            payload.as_str()
        } else {
            "unknown panic payload"
        };

        // 记录位置信息
        if let Some(location) = panic_info.location() {
            tracing::error!(
                panic.message = %message,
                panic.file = location.file(),
                panic.line = location.line(),
                panic.column = location.column(),
                "application panic"
            );
        } else {
            tracing::error!(
                panic.message = %message,
                "application panic"
            );
        }
    }));
}
