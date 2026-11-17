-- +goose Up

UPDATE app.profiles
SET avatar_url = 'avatar:' || (abs(hashtext(handle)) % 1248)
WHERE avatar_url = ''
   OR avatar_url LIKE 'https://img.clerk.com/eyJ0eXBlIjoiZGVmYXVsdCI%';

-- +goose Down

UPDATE app.profiles SET avatar_url = '' WHERE avatar_url LIKE 'avatar:%';
