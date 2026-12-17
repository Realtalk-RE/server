INSERT INTO app.articles
    (id, source_url, source_outlet, topic, headline, dek, sentiment, sentiment_label, body, status, published_at)
SELECT
    ('00000000-0000-4000-8000-' || lpad(story.number::text, 12, '0'))::uuid,
    'https://example.com/mock-news/' || story.number,
    story.outlet,
    story.topic,
    story.headline,
    story.dek,
    story.sentiment,
    story.sentiment_label,
    story.body::jsonb,
    'published',
    now() - story.age
FROM (VALUES
    (1, 'Mock Housing Wire', 'Rates',
     'Mortgage rates slip for a third week and buyers start calling again',
     'A small drop in the 30-year rate takes about $60 off a typical monthly payment. Lenders say the phones are busier.',
     'up', 'Good for buyers', interval '25 minutes',
     $json$[
       {"layout": "stack", "parts": [
         {"image": {"url": "/guides/covers/investors-loan-playbook.jpg", "alt": "Cover of the investor loan playbook", "caption": "Sample picture for local testing."}},
         {"text": "The average 30-year mortgage rate fell again this week, the third drop in a row. On a $350,000 loan, the change is worth about $60 a month."},
         {"heading": "Why it matters"},
         {"text": "Small moves change who qualifies. A buyer who was just over the debt limit last month may be under it today."},
         {"text": "Sellers notice too. More approved buyers means more showings, and homes that sat through the fall could get a second look."}
       ]},
       {"layout": "text-left", "parts": [
         {"heading": "What to do"},
         {"text": "Ask your lender to run your numbers again. If you bought near the peak, check what a refinance costs and how many months it takes to earn that back."}
       ]},
       {"layout": "stack", "parts": [
         {"heading": "Sources"},
         {"text": "Mock Housing Wire, \"Rates ease for third week\". https://example.com/mock-news/1"}
       ]}
     ]$json$),
    (2, 'Sample City Ledger', 'Local',
     'Sample City lets homeowners add a second unit without a hearing',
     'Backyard homes under 900 square feet now need only a building permit.',
     'up', 'Good for owners', interval '2 hours',
     $json$[
       {"layout": "image-left", "parts": [
         {"image": {"url": "/guides/covers/house-hackers-ultimate-guide.jpg", "alt": "Cover of the house hacking guide"}},
         {"heading": "A shorter path"},
         {"text": "The council voted to drop the public hearing for small second units. Owners still need a permit and one parking space."}
       ]},
       {"layout": "stack", "parts": [
         {"text": "City staff expect the wait to fall from seven months to about eight weeks."}
       ]}
     ]$json$),
    (3, 'Example Market Report', 'Market',
     'Homes are taking longer to sell, and price cuts are spreading',
     'The typical listing now sits 52 days, nine more than a year ago. One in four sellers has cut the price.',
     'down', 'Slower sales', interval '5 hours',
     $json$[
       {"layout": "stack", "parts": [
         {"text": "Listings are piling up in markets that ran hottest a few years ago. The typical home now takes 52 days to go under contract."},
         {"heading": "Where buyers have room"},
         {"text": "Price cuts are most common on homes listed above the neighborhood average. Homes priced at or below it still move in about three weeks."}
       ]},
       {"layout": "image-right", "parts": [
         {"heading": "For sellers"},
         {"text": "The first two weeks matter most. A home priced right on day one tends to beat one that chases the market down."},
         {"image": {"url": "/guides/covers/blueprint-for-sellers.jpg", "alt": "Cover of the blueprint for sellers"}}
       ]}
     ]$json$),
    (4, 'Placeholder Policy Daily', 'Policy',
     'State bill would cap rental application fees at $35',
     'The bill also makes landlords return the fee if nobody reviews the application.',
     '', '', interval '9 hours',
     $json$[
       {"layout": "stack", "parts": [
         {"text": "A committee moved the bill forward on a close vote. It goes to the full chamber next month."},
         {"text": "Landlord groups say screening costs more than $35 in some cities. Tenant groups say renters pay for applications that are never opened."}
       ]}
     ]$json$),
    (5, 'Mock Investor Journal', 'Investing',
     'Small investors are buying duplexes again',
     'Two-unit homes drew more offers than single-family rentals last quarter.',
     'up', 'Rising demand', interval '14 hours',
     $json$[
       {"layout": "stack", "parts": [
         {"image": {"url": "/guides/covers/brrrr-investors-ultimate-guide.jpg", "alt": "Cover of the BRRRR investing guide"}},
         {"text": "Investors who own fewer than five homes made up most of the duplex buyers last quarter."},
         {"heading": "The math they like"},
         {"text": "Two rents spread the risk. If one side sits empty, the other still covers part of the payment."}
       ]}
     ]$json$),
    (6, 'Example Market Report', 'Market',
     'Rents flatten as new apartments open',
     'National rent growth slowed to 1.1 percent over the past year.',
     'down', 'Rents cooling', interval '1 day',
     $json$[
       {"layout": "stack", "parts": [
         {"text": "A wave of new buildings is giving renters more choice. In some cities, landlords are offering a free month to fill units."}
       ]}
     ]$json$),
    (7, 'Sample City Ledger', 'Local',
     'Old mill site in Sample Falls will become 240 homes',
     'Work starts in spring. One in ten homes will be priced for local workers.',
     'up', 'New supply', interval '1 day 6 hours',
     $json$[
       {"layout": "stack", "parts": [
         {"text": "The mill closed more than twenty years ago. The plan keeps the brick front and adds shops along the river."}
       ]},
       {"layout": "text-right", "parts": [
         {"heading": "What neighbors asked for"},
         {"text": "The builder agreed to a new crosswalk and a public path after two meetings with residents."}
       ]}
     ]$json$),
    (8, 'Mock Housing Wire', 'Rates',
     'The Fed holds steady and hints at patience',
     'Officials left the short-term rate alone and said they want more good inflation news first.',
     '', '', interval '2 days',
     $json$[
       {"layout": "stack", "parts": [
         {"text": "The decision was expected, so mortgage rates barely moved."},
         {"heading": "The next date to watch"},
         {"text": "The next jobs report lands before the next meeting. A weak one could change the tone."}
       ]}
     ]$json$),
    (9, 'Mock Investor Journal', 'Investing',
     'Insurance is now the bill that breaks a rental deal',
     'Premiums on rental homes rose faster than rents for the third year in a row, and many buyers still budget with an old quote.',
     'down', 'Higher costs', interval '2 days 8 hours',
     $json$[
       {"layout": "stack", "parts": [
         {"image": {"url": "/guides/covers/deal-analysis-checklist.jpg", "alt": "Cover of the deal analysis checklist"}},
         {"text": "A deal that worked on paper two years ago may lose money today, and insurance is often the reason."},
         {"heading": "Get the quote first"},
         {"text": "Ask for a quote on the exact address before you make an offer. Roof age, distance to a hydrant and past claims can double the number."},
         {"heading": "Raise the deductible with care"},
         {"text": "A higher deductible lowers the premium. Keep that amount in cash, or the saving is only a loan from your future self."}
       ]}
     ]$json$),
    (10, 'Placeholder Policy Daily', 'Policy',
     'Three counties pause new short-term rental permits',
     'Owners with a permit can keep hosting. New hosts must wait at least six months.',
     'down', 'Tighter rules', interval '3 days',
     $json$[
       {"layout": "stack", "parts": [
         {"text": "County leaders say they need time to count how many homes are used for short stays."}
       ]}
     ]$json$),
    (11, 'Example Market Report', 'Market',
     'First-time buyers made up a bigger share of sales this fall than in any quarter of the past four years, according to a sample survey written to test a very long headline',
     'More homes on the market and slightly lower rates opened the door.',
     'up', 'More first-time buyers', interval '4 days',
     $json$[
       {"layout": "stack", "parts": [
         {"image": {"url": "/guides/covers/blueprint-for-buyers.jpg", "alt": "Cover of the blueprint for buyers"}},
         {"text": "The typical first-time buyer put down nine percent and looked at eleven homes before buying."}
       ]}
     ]$json$),
    (12, 'Sample City Ledger', 'Investing',
     'A short story with no body text',
     'This one ends at the summary, the way older stories do.',
     '', '', interval '6 days',
     '[]')
) AS story (number, outlet, topic, headline, dek, sentiment, sentiment_label, age, body);
