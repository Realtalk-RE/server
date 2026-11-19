package portfolio

import (
	"context"
	"errors"
	"fmt"
	"strings"
	"time"

	"github.com/google/uuid"
)

var (
	ErrInvalid  = errors.New("invalid property")
	ErrNotFound = errors.New("not found")
)

var PropertyTypes = []string{"single-family", "multifamily", "duplex", "short-term", "fixer", "land", "commercial"}

var Markets = []string{"PHX", "AUS", "DFW", "IND", "LAS"}

const (
	maxNameRunes    = 80
	maxAddressRunes = 200
	maxCityRunes    = 80
	maxUnits        = 1000
	maxDollars      = 1_000_000_000
	maxMonthly      = 10_000_000
)

type Input struct {
	Name            string
	Address         string
	City            string
	Market          string
	Type            string
	Units           int
	PurchasePrice   int
	CurrentValue    int
	LoanBalance     int
	MonthlyRent     int
	MonthlyMortgage int
	MonthlyExpenses int
	PurchasedOn     time.Time
}

type Property struct {
	ID uuid.UUID
	Input
	CreatedAt      time.Time
	UpdatedAt      time.Time
	ValueAsOf      time.Time
	EstimatedValue int
	ValueSource    string
	History        []HistoryPoint
}

func (property Property) MonthlyCashFlow() int {
	return property.MonthlyRent - property.MonthlyMortgage - property.MonthlyExpenses
}

func (property Property) Value() int {
	if property.EstimatedValue > 0 {
		return property.EstimatedValue
	}
	if property.CurrentValue > 0 {
		return property.CurrentValue
	}
	return property.PurchasePrice
}

func (property Property) Equity() int {
	return property.Value() - property.LoanBalance
}

type Summary struct {
	Properties      int
	Doors           int
	Markets         int
	MonthlyRent     int
	MonthlyCashFlow int
	Value           int
	Equity          int
}

func Summarize(properties []Property) Summary {
	summary := Summary{Properties: len(properties)}
	markets := map[string]bool{}
	for _, property := range properties {
		summary.Doors += property.Units
		summary.MonthlyRent += property.MonthlyRent
		summary.MonthlyCashFlow += property.MonthlyCashFlow()
		summary.Value += property.Value()
		summary.Equity += property.Equity()
		if property.Market != "" {
			markets[property.Market] = true
		}
	}
	summary.Markets = len(markets)
	return summary
}

func (input Input) Normalized() (Input, error) {
	input.Name = strings.TrimSpace(input.Name)
	input.Address = strings.TrimSpace(input.Address)
	input.City = strings.TrimSpace(input.City)
	input.Market = strings.ToUpper(strings.TrimSpace(input.Market))
	input.Type = strings.TrimSpace(input.Type)
	if !input.PurchasedOn.IsZero() {
		input.PurchasedOn = input.PurchasedOn.UTC().Truncate(24 * time.Hour)
	}
	if input.Units == 0 {
		input.Units = 1
	}
	switch {
	case input.Name == "" || len([]rune(input.Name)) > maxNameRunes:
		return input, invalid("name must be 1 to %d characters", maxNameRunes)
	case len([]rune(input.Address)) > maxAddressRunes:
		return input, invalid("address must be at most %d characters", maxAddressRunes)
	case input.City == "" || len([]rune(input.City)) > maxCityRunes:
		return input, invalid("city must be 1 to %d characters", maxCityRunes)
	case input.Market != "" && !contains(Markets, input.Market):
		return input, invalid("market must be one of %s, or empty", strings.Join(Markets, ", "))
	case !contains(PropertyTypes, input.Type):
		return input, invalid("type must be one of %s", strings.Join(PropertyTypes, ", "))
	case input.Units < 1 || input.Units > maxUnits:
		return input, invalid("units must be 1 to %d", maxUnits)
	}
	for name, dollars := range map[string]int{
		"purchase price": input.PurchasePrice,
		"current value":  input.CurrentValue,
		"loan balance":   input.LoanBalance,
	} {
		if dollars < 0 || dollars > maxDollars {
			return input, invalid("%s must be 0 to %d", name, maxDollars)
		}
	}
	for name, dollars := range map[string]int{
		"monthly rent":     input.MonthlyRent,
		"monthly mortgage": input.MonthlyMortgage,
		"monthly expenses": input.MonthlyExpenses,
	} {
		if dollars < 0 || dollars > maxMonthly {
			return input, invalid("%s must be 0 to %d", name, maxMonthly)
		}
	}
	return input, nil
}

func invalid(format string, args ...any) error {
	return fmt.Errorf("%w: %s", ErrInvalid, fmt.Sprintf(format, args...))
}

func contains(values []string, value string) bool {
	for _, candidate := range values {
		if candidate == value {
			return true
		}
	}
	return false
}

type Store interface {
	List(ctx context.Context, owner uuid.UUID) ([]Property, error)
	Create(ctx context.Context, owner uuid.UUID, property Property) error
	Update(ctx context.Context, owner uuid.UUID, property Property) (bool, error)
	Delete(ctx context.Context, owner, id uuid.UUID) (bool, error)
}
