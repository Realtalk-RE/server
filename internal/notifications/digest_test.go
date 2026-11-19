package notifications

import (
	"context"
	"errors"
	"strings"
	"testing"
	"time"

	"github.com/google/uuid"
)

type fakeArticles struct {
	found  []DigestArticle
	marked []uuid.UUID
	since  time.Time
}

func (fake *fakeArticles) Unemailed(_ context.Context, since time.Time, _ int) ([]DigestArticle, error) {
	fake.since = since
	return fake.found, nil
}

func (fake *fakeArticles) MarkEmailed(_ context.Context, ids []uuid.UUID) error {
	fake.marked = ids
	return nil
}

type fakeRecipients []string

func (fake fakeRecipients) ArticleEmailRecipients(context.Context) ([]string, error) {
	return fake, nil
}

type fakeDirectory map[string][]string

func (fake fakeDirectory) VerifiedEmails(_ context.Context, clerkUserID string) ([]string, error) {
	return fake[clerkUserID], nil
}

type sentEmail struct{ to, subject, body string }

type fakeSender struct {
	sent    []sentEmail
	failFor string
}

func (fake *fakeSender) SendEmail(_ context.Context, to, subject, body string) error {
	if to == fake.failFor {
		return errors.New("resend down")
	}
	fake.sent = append(fake.sent, sentEmail{to, subject, body})
	return nil
}

func newDigest(found []DigestArticle, recipients fakeRecipients, directory fakeDirectory) (*Digest, *fakeArticles, *fakeSender) {
	articles := &fakeArticles{found: found}
	sender := &fakeSender{}
	return &Digest{
		Articles:   articles,
		Recipients: recipients,
		Directory:  directory,
		Sender:     sender,
		SiteURL:    "https://realtalk.test/",
		Now:        func() time.Time { return time.Date(2026, 11, 18, 12, 0, 0, 0, time.UTC) },
	}, articles, sender
}

func TestDigestEmailsOnlyOptedInMembersWithAVerifiedAddress(t *testing.T) {
	article := DigestArticle{ID: uuid.New(), Headline: "Rents rise", Dek: "Again.", Path: "/news/rents-rise"}
	digest, articles, sender := newDigest(
		[]DigestArticle{article},
		fakeRecipients{"user_a", "user_b"},
		fakeDirectory{"user_a": {"a@example.com"}},
	)

	result, err := digest.Run(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if result.Sent != 1 || result.Skipped != 1 || result.Failed != 0 {
		t.Fatalf("unexpected result %+v", result)
	}
	if len(sender.sent) != 1 || sender.sent[0].to != "a@example.com" {
		t.Fatalf("unexpected sends %+v", sender.sent)
	}
	if sender.sent[0].subject != "Rents rise" {
		t.Fatalf("subject %q", sender.sent[0].subject)
	}
	if len(articles.marked) != 1 || articles.marked[0] != article.ID {
		t.Fatalf("articles not marked emailed: %+v", articles.marked)
	}
}

func TestDigestLinksToArticlesAndTurnOffSettings(t *testing.T) {
	digest, _, sender := newDigest(
		[]DigestArticle{{ID: uuid.New(), Headline: "A <b>", Dek: "d", Path: "/news/a"}},
		fakeRecipients{"user_a"},
		fakeDirectory{"user_a": {"a@example.com"}},
	)
	if _, err := digest.Run(context.Background()); err != nil {
		t.Fatal(err)
	}
	body := sender.sent[0].body
	for _, want := range []string{"https://realtalk.test/news/a", "https://realtalk.test/me/settings/notify", "A &lt;b&gt;"} {
		if !strings.Contains(body, want) {
			t.Fatalf("body missing %q: %s", want, body)
		}
	}
}

func TestDigestSubjectCountsManyArticles(t *testing.T) {
	digest, _, sender := newDigest(
		[]DigestArticle{{ID: uuid.New(), Headline: "One"}, {ID: uuid.New(), Headline: "Two"}},
		fakeRecipients{"user_a"},
		fakeDirectory{"user_a": {"a@example.com"}},
	)
	if _, err := digest.Run(context.Background()); err != nil {
		t.Fatal(err)
	}
	if sender.sent[0].subject != "2 new articles on RealTalk" {
		t.Fatalf("subject %q", sender.sent[0].subject)
	}
}

func TestDigestDoesNothingWithoutNewArticles(t *testing.T) {
	digest, articles, sender := newDigest(nil, fakeRecipients{"user_a"}, fakeDirectory{"user_a": {"a@example.com"}})
	result, err := digest.Run(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if result.Sent != 0 || len(sender.sent) != 0 || articles.marked != nil {
		t.Fatalf("expected a quiet run, got %+v", result)
	}
}

func TestDigestDryRunSendsAndMarksNothing(t *testing.T) {
	digest, articles, sender := newDigest(
		[]DigestArticle{{ID: uuid.New(), Headline: "One"}},
		fakeRecipients{"user_a"},
		fakeDirectory{"user_a": {"a@example.com"}},
	)
	digest.DryRun = true
	result, err := digest.Run(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if result.Sent != 1 || len(sender.sent) != 0 || articles.marked != nil {
		t.Fatalf("dry run changed something: %+v", result)
	}
}

func TestDigestCountsFailedSendsAndKeepsGoing(t *testing.T) {
	digest, _, sender := newDigest(
		[]DigestArticle{{ID: uuid.New(), Headline: "One"}},
		fakeRecipients{"user_a", "user_b"},
		fakeDirectory{"user_a": {"a@example.com"}, "user_b": {"b@example.com"}},
	)
	sender.failFor = "a@example.com"
	result, err := digest.Run(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if result.Failed != 1 || result.Sent != 1 {
		t.Fatalf("unexpected result %+v", result)
	}
}

func TestDigestOnlyLooksBackOneWindow(t *testing.T) {
	digest, articles, _ := newDigest(nil, nil, nil)
	if _, err := digest.Run(context.Background()); err != nil {
		t.Fatal(err)
	}
	want := time.Date(2026, 11, 17, 12, 0, 0, 0, time.UTC)
	if !articles.since.Equal(want) {
		t.Fatalf("since %v, want %v", articles.since, want)
	}
}
