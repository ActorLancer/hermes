SELECT 'CREATE DATABASE hermes_lakekeeper'
WHERE NOT EXISTS (
    SELECT 1 FROM pg_database WHERE datname = 'hermes_lakekeeper'
)\gexec
