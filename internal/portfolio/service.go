package portfolio

import (
	"context"
	"time"

	"github.com/google/uuid"
)

type Service struct {
	store  Store
	values ValueSeries
	now    func() time.Time
	newID  func() uuid.UUID
}

func NewService(store Store) *Service {
	return &Service{store: store, now: time.Now, newID: uuid.New}
}

func (service *Service) WithValues(values ValueSeries) *Service {
	service.values = values
	return service
}

func (service *Service) List(ctx context.Context, owner uuid.UUID) ([]Property, Summary, error) {
	properties, err := service.store.List(ctx, owner)
	if err != nil {
		return nil, Summary{}, err
	}
	properties = service.valuedProperties(ctx, properties)
	return properties, Summarize(properties), nil
}

func (service *Service) Add(ctx context.Context, owner uuid.UUID, input Input) (Property, error) {
	clean, err := input.Normalized()
	if err != nil {
		return Property{}, err
	}
	at := service.now().UTC()
	property := Property{ID: service.newID(), Input: clean, CreatedAt: at, UpdatedAt: at}
	if clean.CurrentValue > 0 {
		property.ValueAsOf = at.Truncate(24 * time.Hour)
	}
	if err := service.store.Create(ctx, owner, property); err != nil {
		return Property{}, err
	}
	return property, nil
}

func (service *Service) Edit(ctx context.Context, owner, id uuid.UUID, input Input) (Property, error) {
	clean, err := input.Normalized()
	if err != nil {
		return Property{}, err
	}
	at := service.now().UTC()
	property := Property{ID: id, Input: clean, UpdatedAt: at}
	property.ValueAsOf, err = service.valueAsOf(ctx, owner, id, clean.CurrentValue, at)
	if err != nil {
		return Property{}, err
	}
	found, err := service.store.Update(ctx, owner, property)
	if err != nil {
		return Property{}, err
	}
	if !found {
		return Property{}, ErrNotFound
	}
	return property, nil
}

func (service *Service) Remove(ctx context.Context, owner, id uuid.UUID) error {
	found, err := service.store.Delete(ctx, owner, id)
	if err != nil {
		return err
	}
	if !found {
		return ErrNotFound
	}
	return nil
}

func (service *Service) valueAsOf(ctx context.Context, owner, id uuid.UUID, value int, at time.Time) (time.Time, error) {
	if value <= 0 {
		return time.Time{}, nil
	}
	existing, err := service.store.List(ctx, owner)
	if err != nil {
		return time.Time{}, err
	}
	for _, property := range existing {
		if property.ID == id && property.CurrentValue == value && !property.ValueAsOf.IsZero() {
			return property.ValueAsOf, nil
		}
	}
	return at.Truncate(24 * time.Hour), nil
}
