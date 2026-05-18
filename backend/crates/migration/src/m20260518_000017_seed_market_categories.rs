use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            INSERT INTO market_categories (code, name, description, sort_order, is_active)
            VALUES
                ('transport_mobility', '交通出行', '交通与出行相关数据集', 10, true),
                ('finance_risk', '金融风控', '金融、征信、风险评估相关数据', 20, true),
                ('city_governance', '城市治理', '城市管理与公共治理相关数据', 30, true),
                ('enterprise_operation', '企业经营', '企业经营分析与运营管理数据', 40, true),
                ('industrial_manufacturing', '工业制造', '工业生产与制造流程相关数据', 50, true),
                ('medical_health', '医疗健康', '医疗、健康、生命科学相关数据', 60, true),
                ('retail_consumer', '零售消费', '零售交易、消费行为与市场数据', 70, true),
                ('environment_energy', '环境能源', '环境监测与能源相关数据', 80, true),
                ('public_open_data', '公共数据', '政府与机构开放公共数据', 90, true),
                ('other', '其他', '其他未归类数据', 100, true)
            ON CONFLICT (code) DO UPDATE
            SET name = EXCLUDED.name,
                description = EXCLUDED.description,
                sort_order = EXCLUDED.sort_order,
                is_active = EXCLUDED.is_active,
                updated_at = NOW();
            "#,
        )
        .await
        .map(|_| ())
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        let db = manager.get_connection();
        db.execute_unprepared(
            r#"
            DELETE FROM market_categories
            WHERE code IN (
                'transport_mobility',
                'finance_risk',
                'city_governance',
                'enterprise_operation',
                'industrial_manufacturing',
                'medical_health',
                'retail_consumer',
                'environment_energy',
                'public_open_data',
                'other'
            );
            "#,
        )
        .await
        .map(|_| ())
    }
}
