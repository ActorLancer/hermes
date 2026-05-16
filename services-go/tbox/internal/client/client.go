package client

import (
	"context"
	"fmt"
	"strings"
	"time"

	"github.com/antihax/optional"
	mailslurp "github.com/mailslurp/mailslurp-client-go"

	"hermes/services-go/tbox/internal/config"
)

// Client wraps the MailSlurp SDK for our operations.
type Client struct {
	api *mailslurp.APIClient
}

// InboxInfo is the public representation of a MailSlurp inbox.
type InboxInfo struct {
	ID           string `json:"id" yaml:"id"`
	EmailAddress string `json:"email_address" yaml:"email_address"`
	Name         string `json:"name,omitempty" yaml:"name,omitempty"`
	CreatedAt    string `json:"created_at,omitempty" yaml:"created_at,omitempty"`
}

// EmailInfo is the public representation of an email.
type EmailInfo struct {
	ID        string `json:"id" yaml:"id"`
	Subject   string `json:"subject" yaml:"subject"`
	Body      string `json:"body" yaml:"body"`
	From      string `json:"from" yaml:"from"`
	To        string `json:"to" yaml:"to"`
	CreatedAt string `json:"created_at" yaml:"created_at"`
}

func New(cfg *config.Config) *Client {
	apiCfg := mailslurp.NewConfiguration()
	apiCfg.AddDefaultHeader("x-api-key", cfg.MailSlurpAPIKey)
	return &Client{api: mailslurp.NewAPIClient(apiCfg)}
}

func (c *Client) ctx() context.Context {
	return context.Background()
}

func strPtr(s *string) string {
	if s == nil {
		return ""
	}
	return *s
}

func timeStr(t time.Time) string {
	return t.Format(time.RFC3339)
}

// CreateInbox creates a random permanent inbox.
func (c *Client) CreateInbox() (*InboxInfo, error) {
	inbox, _, err := c.api.InboxControllerApi.CreateInboxWithDefaults(c.ctx())
	if err != nil {
		return nil, fmt.Errorf("create inbox: %w", err)
	}
	return &InboxInfo{
		ID:           inbox.Id,
		EmailAddress: inbox.EmailAddress,
		Name:         strPtr(inbox.Name),
		CreatedAt:    timeStr(inbox.CreatedAt),
	}, nil
}

// ListInboxes returns all inboxes.
func (c *Client) ListInboxes() ([]InboxInfo, error) {
	page, _, err := c.api.InboxControllerApi.GetAllInboxes(c.ctx(), &mailslurp.GetAllInboxesOpts{
		Size: optional.NewInt32(1000),
	})
	if err != nil {
		return nil, fmt.Errorf("list inboxes: %w", err)
	}
	var inboxes []InboxInfo
	for _, inbox := range page.Content {
		inboxes = append(inboxes, InboxInfo{
			ID:           inbox.Id,
			EmailAddress: strPtr(inbox.EmailAddress),
			Name:         strPtr(inbox.Name),
			CreatedAt:    timeStr(inbox.CreatedAt),
		})
	}
	return inboxes, nil
}

// DeleteInbox deletes an inbox by ID.
func (c *Client) DeleteInbox(inboxID string) error {
	_, err := c.api.InboxControllerApi.DeleteInbox(c.ctx(), inboxID)
	if err != nil {
		return fmt.Errorf("delete inbox: %w", err)
	}
	return nil
}

// CleanInbox removes all emails from an inbox (keeps the inbox).
func (c *Client) CleanInbox(inboxID string) error {
	_, err := c.api.InboxControllerApi.DeleteAllInboxEmails(c.ctx(), inboxID)
	if err != nil {
		return fmt.Errorf("clean inbox: %w", err)
	}
	return nil
}

// GetLatestEmail returns the most recent email in the inbox.
func (c *Client) GetLatestEmail(inboxID string) (*EmailInfo, error) {
	page, _, err := c.api.InboxControllerApi.GetInboxEmailsPaginated(c.ctx(), inboxID, &mailslurp.GetInboxEmailsPaginatedOpts{
		Size: optional.NewInt32(1),
		Sort: optional.NewString("DESC"),
	})
	if err != nil {
		return nil, fmt.Errorf("get latest email: %w", err)
	}
	if len(page.Content) == 0 {
		return nil, fmt.Errorf("no emails found in inbox %s", inboxID)
	}

	emailPreview := page.Content[0]
	full, _, err := c.api.EmailControllerApi.GetEmail(c.ctx(), emailPreview.Id)
	if err != nil {
		return nil, fmt.Errorf("get full email: %w", err)
	}

	to := ""
	if len(full.To) > 0 {
		to = full.To[0]
	}

	return &EmailInfo{
		ID:        full.Id,
		Subject:   strPtr(full.Subject),
		Body:      strPtr(full.Body),
		From:      strPtr(full.From),
		To:        to,
		CreatedAt: timeStr(full.CreatedAt),
	}, nil
}

// ExtractCodeFromLatestEmail uses MailSlurp's built-in code extraction on the latest email.
func (c *Client) ExtractCodeFromLatestEmail(inboxID string) (*string, *EmailInfo, error) {
	page, _, err := c.api.InboxControllerApi.GetInboxEmailsPaginated(c.ctx(), inboxID, &mailslurp.GetInboxEmailsPaginatedOpts{
		Size: optional.NewInt32(1),
		Sort: optional.NewString("DESC"),
	})
	if err != nil {
		return nil, nil, fmt.Errorf("get latest email: %w", err)
	}
	if len(page.Content) == 0 {
		return nil, nil, fmt.Errorf("no emails found in inbox %s", inboxID)
	}

	emailPreview := page.Content[0]
	emailID := emailPreview.Id

	// Use MailSlurp's built-in code extraction.
	codes, _, err := c.api.EmailControllerApi.GetEmailCodes(c.ctx(), emailID, nil)
	if err != nil {
		return nil, nil, fmt.Errorf("extract codes: %w", err)
	}

	full, _, err := c.api.EmailControllerApi.GetEmail(c.ctx(), emailID)
	if err != nil {
		return nil, nil, fmt.Errorf("get full email: %w", err)
	}

	to := ""
	if len(full.To) > 0 {
		to = full.To[0]
	}

	info := &EmailInfo{
		ID:        full.Id,
		Subject:   strPtr(full.Subject),
		Body:      strPtr(full.Body),
		From:      strPtr(full.From),
		To:        to,
		CreatedAt: timeStr(full.CreatedAt),
	}

	if codes.Found && codes.Code != nil {
		return codes.Code, info, nil
	}
	return nil, info, nil
}

// ExtractCodeFromInboxFiltered scans recent emails in DESC order and returns the first code
// that matches optional subject keyword and created-at lower bound (unix seconds).
func (c *Client) ExtractCodeFromInboxFiltered(
	inboxID string,
	subjectContains string,
	sinceUnix int64,
) (*string, *EmailInfo, error) {
	page, _, err := c.api.InboxControllerApi.GetInboxEmailsPaginated(c.ctx(), inboxID, &mailslurp.GetInboxEmailsPaginatedOpts{
		Size: optional.NewInt32(20),
		Sort: optional.NewString("DESC"),
	})
	if err != nil {
		return nil, nil, fmt.Errorf("list inbox emails: %w", err)
	}
	if len(page.Content) == 0 {
		return nil, nil, fmt.Errorf("no emails found in inbox %s", inboxID)
	}

	needle := strings.TrimSpace(strings.ToLower(subjectContains))
	for _, preview := range page.Content {
		if sinceUnix > 0 && preview.CreatedAt.Unix() < sinceUnix {
			continue
		}

		full, _, err := c.api.EmailControllerApi.GetEmail(c.ctx(), preview.Id)
		if err != nil {
			continue
		}
		subject := strings.TrimSpace(strPtr(full.Subject))
		if needle != "" && !strings.Contains(strings.ToLower(subject), needle) {
			continue
		}

		to := ""
		if len(full.To) > 0 {
			to = full.To[0]
		}
		info := &EmailInfo{
			ID:        full.Id,
			Subject:   subject,
			Body:      strPtr(full.Body),
			From:      strPtr(full.From),
			To:        to,
			CreatedAt: timeStr(full.CreatedAt),
		}

		codes, _, err := c.api.EmailControllerApi.GetEmailCodes(c.ctx(), preview.Id, nil)
		if err == nil && codes.Found && codes.Code != nil {
			return codes.Code, info, nil
		}
		return nil, info, nil
	}

	return nil, nil, fmt.Errorf("no emails matched filter in inbox %s", inboxID)
}
