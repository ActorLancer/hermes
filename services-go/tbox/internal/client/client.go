package client

import (
	"bytes"
	"crypto/tls"
	"fmt"
	"io"
	stdmail "net/mail"
	"strings"
	"time"

	"github.com/emersion/go-imap"
	imapclient "github.com/emersion/go-imap/client"
	gomail "github.com/emersion/go-message/mail"

	"hermes/services-go/tbox/internal/config"
	"hermes/services-go/tbox/internal/mail"
)

// Client wraps IMAP operations across multiple providers.
type Client struct {
	cfg    *config.Config
	dialer func(addr string, tlsConfig *tls.Config) (imapConn, error)
	sleep  func(d time.Duration)
}

type imapConn interface {
	Login(username, password string) error
	Select(mailbox string, readOnly bool) (*imap.MailboxStatus, error)
	Fetch(seqset *imap.SeqSet, items []imap.FetchItem, ch chan *imap.Message) error
	Logout() error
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
	return &Client{
		cfg: cfg,
		dialer: func(addr string, tlsConfig *tls.Config) (imapConn, error) {
			return imapclient.DialTLS(addr, tlsConfig)
		},
		sleep: time.Sleep,
	}
}

// GetLatestEmail returns the most recent email in the configured inbox.
func (c *Client) GetLatestEmail(email string) (*EmailInfo, error) {
	if c.cfg == nil {
		return nil, fmt.Errorf("config is not initialized")
	}

	account, err := c.cfg.FindMailAccount(email)
	if err != nil {
		return nil, err
	}
	settings, err := mail.ResolveConnectionSettings(mail.AccountConfig{
		Provider:          account.Provider,
		Email:             account.Email,
		Region:            account.Region,
		IMAPHostOverride:  account.IMAPHostOverride,
		AutoInferProvider: account.AutoInferProvider,
	})
	if err != nil {
		return nil, fmt.Errorf("resolve provider settings for %s: %w", account.Email, err)
	}

	if c.sleep != nil {
		c.sleep(time.Duration(c.cfg.RequestDelaySeconds) * time.Second)
	}

	conn, err := c.dialer(settings.IMAPAddress(), &tls.Config{ServerName: settings.TLSServerName})
	if err != nil {
		return nil, fmt.Errorf("connect %s imap (%s): %w", settings.Provider, settings.IMAPAddress(), err)
	}
	defer conn.Logout()

	credentials, err := mail.StrategyForMode(settings.AuthMode).Build(account.Email, account.AuthCode)
	if err != nil {
		return nil, fmt.Errorf("prepare auth for provider %s: %w", settings.Provider, err)
	}

	if err := conn.Login(credentials.Username, credentials.Secret); err != nil {
		return nil, fmt.Errorf("imap login failed for %s: %w", account.Email, err)
	}

	mbox, err := conn.Select("INBOX", true)
	if err != nil {
		return nil, fmt.Errorf("select inbox: %w", err)
	}
	if mbox.Messages == 0 {
		return nil, fmt.Errorf("no emails found in inbox %s", account.Email)
	}

	seqset := new(imap.SeqSet)
	seqset.AddNum(mbox.Messages)

	section := &imap.BodySectionName{}
	items := []imap.FetchItem{imap.FetchEnvelope, imap.FetchInternalDate, imap.FetchUid, section.FetchItem()}

	messages := make(chan *imap.Message, 1)
	if err := conn.Fetch(seqset, items, messages); err != nil {
		return nil, fmt.Errorf("fetch latest email: %w", err)
	}

	msg := <-messages
	if msg == nil {
		return nil, fmt.Errorf("latest email not found for %s", account.Email)
	}

	body, err := parseBody(msg, section)
	if err != nil {
		return nil, fmt.Errorf("parse latest email body: %w", err)
	}

	subject := ""
	from := ""
	to := ""
	createdAt := msg.InternalDate.Format(time.RFC3339)
	uid := fmt.Sprintf("%d", msg.Uid)

	if msg.Envelope != nil {
		subject = strings.TrimSpace(msg.Envelope.Subject)
		from = firstAddress(msg.Envelope.From)
		to = firstAddress(msg.Envelope.To)
		if !msg.Envelope.Date.IsZero() {
			createdAt = msg.Envelope.Date.Format(time.RFC3339)
		}
	}

	return &EmailInfo{
		ID:        uid,
		Subject:   subject,
		Body:      body,
		From:      from,
		To:        to,
		CreatedAt: createdAt,
	}, nil
}

func firstAddress(addrs []*imap.Address) string {
	if len(addrs) == 0 || addrs[0] == nil {
		return ""
	}
	mailbox := strings.TrimSpace(addrs[0].MailboxName)
	host := strings.TrimSpace(addrs[0].HostName)
	if mailbox == "" || host == "" {
		return ""
	}
	return mailbox + "@" + host
}

func parseBody(msg *imap.Message, section *imap.BodySectionName) (string, error) {
	literal := msg.GetBody(section)
	if literal == nil {
		return "", fmt.Errorf("email body is empty")
	}

	raw, err := io.ReadAll(literal)
	if err != nil {
		return "", fmt.Errorf("read body literal: %w", err)
	}
	if len(raw) == 0 {
		return "", fmt.Errorf("email body is empty")
	}

	parsedBody, err := parseBodyWithMime(raw)
	if err == nil && strings.TrimSpace(parsedBody) != "" {
		return strings.TrimSpace(parsedBody), nil
	}

	msgRaw, err := stdmail.ReadMessage(bytes.NewReader(raw))
	if err != nil {
		return strings.TrimSpace(string(raw)), nil
	}
	fallbackBody, err := io.ReadAll(msgRaw.Body)
	if err != nil {
		return strings.TrimSpace(string(raw)), nil
	}
	if strings.TrimSpace(string(fallbackBody)) == "" {
		return strings.TrimSpace(string(raw)), nil
	}
	return strings.TrimSpace(string(fallbackBody)), nil
}

func parseBodyWithMime(raw []byte) (string, error) {
	mr, err := gomail.CreateReader(bytes.NewReader(raw))
	if err != nil {
		return "", err
	}

	var plainTextBody string
	var htmlBody string

	for {
		part, err := mr.NextPart()
		if err == io.EOF {
			break
		}
		if err != nil {
			return "", err
		}

		h, ok := part.Header.(*gomail.InlineHeader)
		if !ok {
			continue
		}

		contentType, _, _ := h.ContentType()
		partBytes, err := io.ReadAll(part.Body)
		if err != nil {
			return "", err
		}
		text := strings.TrimSpace(string(partBytes))
		if text == "" {
			continue
		}

		if strings.HasPrefix(contentType, "text/plain") && plainTextBody == "" {
			plainTextBody = text
			continue
		}
		if strings.HasPrefix(contentType, "text/html") && htmlBody == "" {
			htmlBody = text
		}
	}

	if plainTextBody != "" {
		return plainTextBody, nil
	}
	if htmlBody != "" {
		return htmlBody, nil
	}
	return "", nil
}
