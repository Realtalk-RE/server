package landlord

import (
	"context"
	"crypto/rand"
	"errors"
	"fmt"
	"math/big"
	"os"
	"slices"
	"testing"
	"time"

	"github.com/BetterGuests/BetterGuests-Server/internal/accounts"
	"github.com/google/uuid"
	"github.com/jackc/pgx/v5/pgxpool"
)

type priceFixture struct {
	t     *testing.T
	ctx   context.Context
	pool  *pgxpool.Pool
	store *PostgresStore
	zip   string
}

func newPriceFixture(t *testing.T) priceFixture {
	t.Helper()
	databaseURL := os.Getenv("TEST_DATABASE_URL")
	if databaseURL == "" {
		t.Skip("set TEST_DATABASE_URL through go run ./cmd/dev test")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	t.Cleanup(cancel)
	pool, err := pgxpool.New(ctx, databaseURL)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(pool.Close)
	return priceFixture{t: t, ctx: ctx, pool: pool, store: NewPostgresStore(pool), zip: randomZip(t)}
}

func randomZip(t *testing.T) string {
	t.Helper()
	n, err := rand.Int(rand.Reader, big.NewInt(100_000))
	if err != nil {
		t.Fatal(err)
	}
	return fmt.Sprintf("%05d", n.Int64())
}

func (f priceFixture) member() uuid.UUID {
	f.t.Helper()
	id, err := accounts.NewAccountService(accounts.NewPostgresAccountStore(f.pool)).EnsureAccount(f.ctx, "clerk-"+uuid.NewString())
	if err != nil {
		f.t.Fatal(err)
	}
	return id
}

type reported struct {
	amount      int
	paidDaysAgo int
	sentDaysAgo int
	service     string
	zip         string
	id          uuid.UUID
}

func (f priceFixture) report(author uuid.UUID, r reported) uuid.UUID {
	f.t.Helper()
	if r.service == "" {
		r.service = "rekey"
	}
	if r.zip == "" {
		r.zip = f.zip
	}
	if r.id == uuid.Nil {
		r.id = uuid.New()
	}
	today := time.Now().UTC().Truncate(24 * time.Hour)
	err := f.store.CreatePriceReport(f.ctx, PriceReport{
		ID: r.id, Author: author, Zip: r.zip, Service: r.service, Amount: r.amount,
		PaidOn: today.AddDate(0, 0, -r.paidDaysAgo), Created: today.AddDate(0, 0, -r.sentDaysAgo),
	})
	if err != nil {
		f.t.Fatal(err)
	}
	return r.id
}

func (f priceFixture) lines() []PriceLine {
	f.t.Helper()
	lines, err := f.store.PriceSummary(f.ctx, f.zip)
	if err != nil {
		f.t.Fatal(err)
	}
	return lines
}

func (f priceFixture) onlyLine() PriceLine {
	f.t.Helper()
	lines := f.lines()
	if len(lines) != 1 {
		f.t.Fatalf("lines = %+v, want exactly one", lines)
	}
	return lines[0]
}

func (f priceFixture) zipListed() bool {
	f.t.Helper()
	zips, err := f.store.PriceZips(f.ctx)
	if err != nil {
		f.t.Fatal(err)
	}
	return slices.ContainsFunc(zips, func(z ZipSummary) bool { return z.Zip == f.zip })
}

func assertAmounts(t *testing.T, line PriceLine, low, median, high, reports int) {
	t.Helper()
	if line.Low != low || line.Median != median || line.High != high || line.Reports != reports {
		t.Fatalf("low/median/high/reports = %d/%d/%d/%d, want %d/%d/%d/%d",
			line.Low, line.Median, line.High, line.Reports, low, median, high, reports)
	}
}

func TestPriceSummaryOneMemberWithManyReportsCannotControlTheNumbers(t *testing.T) {
	f := newPriceFixture(t)
	f.report(f.member(), reported{amount: 100})
	f.report(f.member(), reported{amount: 120})
	flooder := f.member()
	for i := 0; i < 20; i++ {
		f.report(flooder, reported{amount: 900_000, sentDaysAgo: 20 - i})
	}

	assertAmounts(t, f.onlyLine(), 100, 120, 900_000, 3)
}

func TestPriceSummaryCountsOnlyEachMembersLatestSubmittedReport(t *testing.T) {
	f := newPriceFixture(t)
	corrected := f.member()
	f.report(corrected, reported{amount: 9000, paidDaysAgo: 1, sentDaysAgo: 3})
	f.report(corrected, reported{amount: 110, paidDaysAgo: 40, sentDaysAgo: 2})
	f.report(f.member(), reported{amount: 100, paidDaysAgo: 50})
	f.report(f.member(), reported{amount: 130, paidDaysAgo: 60})

	line := f.onlyLine()
	assertAmounts(t, line, 100, 110, 130, 3)
	if want := time.Now().UTC().AddDate(0, 0, -40).Format("2006-01-02"); line.Latest.Format("2006-01-02") != want {
		t.Fatalf("latest = %s, want %s from the counted reports", line.Latest.Format("2006-01-02"), want)
	}
}

func TestPriceSummaryReportsSubmittedAtTheSameInstantCountOnce(t *testing.T) {
	f := newPriceFixture(t)
	twice := f.member()
	low := uuid.MustParse("00000000" + uuid.NewString()[8:])
	high := uuid.MustParse("ffffffff" + uuid.NewString()[8:])
	f.report(twice, reported{amount: 500, id: high})
	f.report(twice, reported{amount: 5, id: low})
	f.report(f.member(), reported{amount: 100})
	f.report(f.member(), reported{amount: 130})

	assertAmounts(t, f.onlyLine(), 100, 130, 500, 3)
}

func TestPriceSummaryRepeatReportsDoNotReachTheMemberMinimum(t *testing.T) {
	f := newPriceFixture(t)
	first, second := f.member(), f.member()
	for i := 0; i < 3; i++ {
		f.report(first, reported{amount: 100})
		f.report(second, reported{amount: 200})
	}

	if lines := f.lines(); len(lines) != 0 {
		t.Fatalf("lines = %+v, want none with two members", lines)
	}
	if f.zipListed() {
		t.Fatal("zip listed with only two members")
	}
}

func TestPriceSummaryLatestReportIsPerServiceAndZip(t *testing.T) {
	f := newPriceFixture(t)
	busy := f.member()
	f.report(busy, reported{amount: 100, sentDaysAgo: 3})
	f.report(busy, reported{amount: 700, service: "plumber-visit", sentDaysAgo: 2})
	f.report(busy, reported{amount: 800, zip: randomZip(t), sentDaysAgo: 1})
	for _, amount := range []int{90, 110} {
		author := f.member()
		f.report(author, reported{amount: amount})
		f.report(author, reported{amount: amount * 10, service: "plumber-visit"})
	}

	lines := f.lines()
	if len(lines) != 2 {
		t.Fatalf("lines = %+v", lines)
	}
	assertAmounts(t, lines[0], 700, 900, 1100, 3)
	assertAmounts(t, lines[1], 90, 100, 110, 3)
}

func TestPriceSummaryNewerSubmissionOfAnExpiredPriceDoesNotHideACurrentOne(t *testing.T) {
	f := newPriceFixture(t)
	returning := f.member()
	f.report(returning, reported{amount: 110, paidDaysAgo: 10, sentDaysAgo: 5})
	f.report(returning, reported{amount: 9000, paidDaysAgo: 3 * 366, sentDaysAgo: 1})
	f.report(f.member(), reported{amount: 100})
	f.report(f.member(), reported{amount: 130})

	assertAmounts(t, f.onlyLine(), 100, 110, 130, 3)
}

func TestDeletePriceReportRequiresTheOwner(t *testing.T) {
	f := newPriceFixture(t)
	owner := f.member()
	ownerReport := f.report(owner, reported{amount: 100})
	other := f.member()
	f.report(other, reported{amount: 120})
	f.report(f.member(), reported{amount: 130})

	if err := f.store.DeletePriceReport(f.ctx, other, ownerReport); !errors.Is(err, ErrNotFound) {
		t.Fatalf("another member's delete: err = %v, want ErrNotFound", err)
	}
	assertAmounts(t, f.onlyLine(), 100, 120, 130, 3)
	if !f.zipListed() {
		t.Fatal("zip should be listed with three members")
	}

	if err := f.store.DeletePriceReport(f.ctx, owner, ownerReport); err != nil {
		t.Fatal(err)
	}
	if lines := f.lines(); len(lines) != 0 {
		t.Fatalf("lines = %+v, want none after dropping below three members", lines)
	}
	if f.zipListed() {
		t.Fatal("zip still listed after dropping below three members")
	}
	if err := f.store.DeletePriceReport(f.ctx, owner, ownerReport); !errors.Is(err, ErrNotFound) {
		t.Fatalf("second delete: err = %v, want ErrNotFound", err)
	}
}

func TestDeletingTheLatestPriceReportRestoresTheEarlierOne(t *testing.T) {
	f := newPriceFixture(t)
	owner := f.member()
	f.report(owner, reported{amount: 110, sentDaysAgo: 2})
	mistake := f.report(owner, reported{amount: 9000, sentDaysAgo: 1})
	f.report(f.member(), reported{amount: 100})
	f.report(f.member(), reported{amount: 130})

	if err := f.store.DeletePriceReport(f.ctx, owner, mistake); err != nil {
		t.Fatal(err)
	}
	assertAmounts(t, f.onlyLine(), 100, 110, 130, 3)
}

func TestPriceFunctionsKeepTheirSecuritySettings(t *testing.T) {
	f := newPriceFixture(t)
	for _, signature := range []string{"app.price_summary(text,integer)", "app.price_zips(integer)"} {
		t.Run(signature, func(t *testing.T) {
			var definer, appCanExecute, publicCanExecute bool
			var volatility, owner string
			var settings []string
			err := f.pool.QueryRow(f.ctx, `
				SELECT p.prosecdef, p.provolatile::text, pg_get_userbyid(p.proowner), p.proconfig,
				       has_function_privilege(current_user, p.oid, 'EXECUTE'),
				       EXISTS (SELECT 1 FROM aclexplode(COALESCE(p.proacl, acldefault('f', p.proowner))) a
				               WHERE a.grantee = 0)
				FROM pg_proc p WHERE p.oid = to_regprocedure($1)`, signature).
				Scan(&definer, &volatility, &owner, &settings, &appCanExecute, &publicCanExecute)
			if err != nil {
				t.Fatal(err)
			}
			if !definer || volatility != "s" || !appCanExecute || publicCanExecute {
				t.Fatalf("definer = %v volatility = %s app = %v public = %v", definer, volatility, appCanExecute, publicCanExecute)
			}
			if want := os.Getenv("DB_EXPECTED_MIGRATOR_ROLE"); want != "" && owner != want {
				t.Fatalf("owner = %s, want %s", owner, want)
			}
			if !slices.Equal(settings, []string{"search_path=pg_catalog, app"}) {
				t.Fatalf("settings = %v", settings)
			}
		})
	}
}
