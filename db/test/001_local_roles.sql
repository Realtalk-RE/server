\ir ../bootstrap/001_roles_and_schema.sql

-- These credentials exist only inside the disposable local test container.
ALTER ROLE realtalk_migrator PASSWORD 'realtalk_migrator_test';
ALTER ROLE realtalk_app PASSWORD 'realtalk_app_test';
