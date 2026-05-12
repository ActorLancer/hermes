//! 数据库事务
//! 
//! 数据库持久层的事务控制模块

pub use sea_orm::TransactionTrait;

use sea_orm::{DatabaseConnection, DatabaseTransaction, DbErr};

// TODO
//  - commit/rollback 辅助封装
//  - 闭包式事务执行器（自动提交/回滚）
//  - 统一错误映射（InfraDbError）
//  - 事务日志与超时策略
//  - 跨仓储事务边界约定（给 app-service 用）

pub async fn begin_transaction(db: &DatabaseConnection) -> Result<DatabaseTransaction, DbErr> {
    db.begin().await
}
