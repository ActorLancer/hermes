package cmd

import (
	"github.com/spf13/cobra"

	"hermes/services-go/tbox/internal/extractor"
	"hermes/services-go/tbox/internal/result"
)

var customPattern string
var subjectContains string
var sinceUnix int64

var emailCmd = &cobra.Command{
	Use:   "email",
	Short: "Read emails and extract verification codes",
	Long:  "Retrieve emails from an inbox and extract verification codes.",
}

var emailLatestCmd = &cobra.Command{
	Use:   "latest <inbox-id>",
	Short: "Get the latest email from an inbox",
	Long:  "Retrieve the most recent email from the specified inbox, including subject, body, sender, and recipient.",
	Args:  cobra.ExactArgs(1),
	RunE: func(cmd *cobra.Command, args []string) error {
		inboxID := args[0]
		email, err := mailClient.GetLatestEmail(inboxID)
		if err != nil {
			res := result.Error(err.Error())
			return res.Format(outputFmt)
		}
		out := result.EmailOutput{
			ID:        email.ID,
			Subject:   email.Subject,
			Body:      email.Body,
			From:      email.From,
			To:        email.To,
			CreatedAt: email.CreatedAt,
		}
		res := result.Success(out)
		return res.Format(outputFmt)
	},
}

var emailExtractCmd = &cobra.Command{
	Use:   "extract <inbox-id>",
	Short: "Extract verification code from the latest email",
	Long:  "Retrieve the latest email and extract a verification code using MailSlurp's built-in extraction or a custom regex pattern.",
	Args:  cobra.ExactArgs(1),
	RunE: func(cmd *cobra.Command, args []string) error {
		inboxID := args[0]

		if subjectContains != "" || sinceUnix > 0 {
			code, email, err := mailClient.ExtractCodeFromInboxFiltered(inboxID, subjectContains, sinceUnix)
			if err != nil {
				res := result.Error(err.Error())
				return res.Format(outputFmt)
			}
			if email == nil {
				res := result.Error("no email matched filter")
				return res.Format(outputFmt)
			}
			if code == nil {
				c, extractErr := extractor.ExtractWithPattern(email.Body, email.Subject, customPattern)
				if extractErr != nil {
					res := result.Errorf("extract with filter fallback: %v", extractErr)
					return res.Format(outputFmt)
				}
				if c == nil {
					res := result.Error("no verification code found in filtered email")
					return res.Format(outputFmt)
				}
				code = &c.Code
			}
			out := result.ExtractOutput{
				Code: *code,
				Email: result.EmailOutput{
					ID:        email.ID,
					Subject:   email.Subject,
					Body:      email.Body,
					From:      email.From,
					To:        email.To,
					CreatedAt: email.CreatedAt,
				},
			}
			res := result.Success(out)
			return res.Format(outputFmt)
		}

		// If a custom pattern is provided, use our regex extractor.
		if customPattern != "" {
			email, err := mailClient.GetLatestEmail(inboxID)
			if err != nil {
				res := result.Error(err.Error())
				return res.Format(outputFmt)
			}
			code, err := extractor.ExtractWithPattern(email.Body, email.Subject, customPattern)
			if err != nil {
				res := result.Errorf("extract with custom pattern: %v", err)
				return res.Format(outputFmt)
			}
			if code == nil {
				res := result.Error("no verification code found with the given pattern")
				return res.Format(outputFmt)
			}
			out := result.ExtractOutput{
				Code: code.Code,
				Email: result.EmailOutput{
					ID:        email.ID,
					Subject:   email.Subject,
					Body:      email.Body,
					From:      email.From,
					To:        email.To,
					CreatedAt: email.CreatedAt,
				},
			}
			res := result.Success(out)
			return res.Format(outputFmt)
		}

		// Use MailSlurp's built-in code extraction.
		code, email, err := mailClient.ExtractCodeFromLatestEmail(inboxID)
		if err != nil {
			res := result.Error(err.Error())
			return res.Format(outputFmt)
		}

		if code == nil {
			// Fallback to regex extraction.
			c, extractErr := extractor.Extract(email.Body, email.Subject)
			if extractErr != nil {
				res := result.Errorf("extract code fallback: %v", extractErr)
				return res.Format(outputFmt)
			}
			if c == nil {
				res := result.Error("no verification code found in the latest email")
				return res.Format(outputFmt)
			}
			code = &c.Code
		}

		out := result.ExtractOutput{
			Code: *code,
			Email: result.EmailOutput{
				ID:        email.ID,
				Subject:   email.Subject,
				Body:      email.Body,
				From:      email.From,
				To:        email.To,
				CreatedAt: email.CreatedAt,
			},
		}
		res := result.Success(out)
		return res.Format(outputFmt)
	},
}

func init() {
	emailExtractCmd.Flags().StringVarP(&customPattern, "pattern", "p", "", "Custom regex pattern for verification code extraction")
	emailExtractCmd.Flags().StringVar(&subjectContains, "subject-contains", "", "Filter emails by subject keyword (case-insensitive)")
	emailExtractCmd.Flags().Int64Var(&sinceUnix, "since-unix", 0, "Only consider emails created at or after this Unix timestamp")
	emailCmd.AddCommand(emailLatestCmd)
	emailCmd.AddCommand(emailExtractCmd)
}
