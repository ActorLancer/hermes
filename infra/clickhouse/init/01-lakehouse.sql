SET allow_experimental_database_iceberg = 1;

CREATE DATABASE IF NOT EXISTS hermes_lakehouse
ENGINE = DataLakeCatalog('http://lakekeeper:8181/catalog', 'minioadmin', 'minioadmin')
SETTINGS
    catalog_type = 'rest',
    storage_endpoint = 'http://minio:9000/hermes-lakehouse',
    warehouse = 'hermes';
