INSERT INTO app.creator_posts
    (platform, handle, external_id, creator_id, title, excerpt, url, image_url, published_at)
SELECT
    sample.platform,
    sample.handle,
    'sample-' || sample.number,
    sample.creator_id,
    sample.title,
    sample.excerpt,
    'https://example.com/mock-creators/' || sample.number,
    '',
    now() - sample.age
FROM (VALUES
    (1, 'youtube', 'biggerpockets', 'biggerpockets',
     'Sample video: running the numbers on a duplex', '', interval '1 hour'),
    (2, 'podcast', '594419649', 'biggerpockets',
     'Sample episode: what to check before you buy your first rental', '', interval '3 hours'),
    (3, 'x', 'CoachChadCarson', 'coach-carson',
     '', 'Sample post: rent, taxes, insurance, repairs and vacancy come out before cash flow does.', interval '5 hours'),
    (4, 'blog', 'www.biggerpockets.com', 'biggerpockets',
     'Sample article: how a refinance changes your monthly cash flow', '', interval '9 hours'),
    (5, 'instagram', 'coachchadcarson', 'coach-carson',
     '', 'Sample post: before and after on a rental rehab that stayed on budget.', interval '1 day'),
    (6, 'podcast', '1448707654', 'coach-carson',
     'Sample episode: paying off a rental early, with the math', '', interval '2 days')
) AS sample (number, platform, handle, creator_id, title, excerpt, age);
