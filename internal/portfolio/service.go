package portfolio

import (
	"context"
	"time"

	"github.com/google/uuid"
)

type Service struct {
	store Store
	now   func() time.Time
	newID func() uuid.UUID
}

func NewService(store Store) *Service {
	return &Service{store: store, now: time.Now, newID: uuid.New}
}

func (service *Service) List(ctx context.Context, owner uuid.UUID) ([]Property, Summary, error) {
	properties, err := service.store.List(ctx, owner)
	if err != nil {
		return nil, Summary{}, err
	}
	return properties, Summarize(properties), nil
}

func (service *Service) Add(ctx context.Context, owner uuid.UUID, input Input) (Property, error) {
	clean, err := input.Normalized()
	if err != nil {
		return Property{}, err
	}
	at := service.now().UTC()
	property := Property{ID: service.newID(), Input: clean, CreatedAt: at, UpdatedAt: at}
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
	property := Property{ID: id, Input: clean, UpdatedAt: service.now().UTC()}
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
