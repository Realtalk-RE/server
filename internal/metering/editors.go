package metering

import (
	"context"

	"github.com/google/uuid"
)

type EditorCheck interface {
	Allowed(ctx context.Context) bool
}

type editorsOrMembers struct {
	editors EditorCheck
	members MembershipChecker
}

func EditorsOrMembers(editors EditorCheck, members MembershipChecker) MembershipChecker {
	return editorsOrMembers{editors: editors, members: members}
}

func (checker editorsOrMembers) IsMember(ctx context.Context, accountID uuid.UUID) (bool, error) {
	if checker.editors != nil && checker.editors.Allowed(ctx) {
		return true, nil
	}
	return checker.members.IsMember(ctx, accountID)
}
