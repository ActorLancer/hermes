package cmd

import (
	"fmt"

	"github.com/spf13/cobra"

	"hermes/services-go/tbox/internal/result"
)

var count int

var inboxCmd = &cobra.Command{
	Use:   "inbox",
	Short: "Manage MailSlurp inboxes",
	Long:  "Create, list, clean, and delete MailSlurp inboxes.",
}

var inboxCreateCmd = &cobra.Command{
	Use:   "create",
	Short: "Create random permanent inboxes",
	Long:  "Create one or more random permanent MailSlurp inboxes.",
	RunE: func(cmd *cobra.Command, args []string) error {
		if count < 1 {
			count = 1
		}

		var inboxes []result.InboxOutput
		for i := 0; i < count; i++ {
			inbox, err := mailClient.CreateInbox()
			if err != nil {
				res := result.Error(err.Error())
				return res.Format(outputFmt)
			}
			inboxes = append(inboxes, result.InboxOutput{
				ID:           inbox.ID,
				EmailAddress: inbox.EmailAddress,
				Name:         inbox.Name,
				CreatedAt:    inbox.CreatedAt,
			})
		}

		if count == 1 {
			res := result.Success(inboxes[0])
			return res.Format(outputFmt)
		}
		res := result.Success(inboxes)
		return res.Format(outputFmt)
	},
}

var inboxListCmd = &cobra.Command{
	Use:   "list",
	Short: "List all inboxes",
	Long:  "List all existing MailSlurp inboxes.",
	RunE: func(cmd *cobra.Command, args []string) error {
		inboxes, err := mailClient.ListInboxes()
		if err != nil {
			res := result.Error(err.Error())
			return res.Format(outputFmt)
		}
		if len(inboxes) == 0 {
			res := result.Success([]result.InboxOutput{})
			return res.Format(outputFmt)
		}

		var out []result.InboxOutput
		for _, inbox := range inboxes {
			out = append(out, result.InboxOutput{
				ID:           inbox.ID,
				EmailAddress: inbox.EmailAddress,
				Name:         inbox.Name,
				CreatedAt:    inbox.CreatedAt,
			})
		}
		res := result.Success(out)
		return res.Format(outputFmt)
	},
}

var inboxCleanCmd = &cobra.Command{
	Use:   "clean <inbox-id>",
	Short: "Delete all emails in an inbox",
	Long:  "Remove all emails from the specified inbox without deleting the inbox itself.",
	Args:  cobra.ExactArgs(1),
	RunE: func(cmd *cobra.Command, args []string) error {
		inboxID := args[0]
		if err := mailClient.CleanInbox(inboxID); err != nil {
			res := result.Error(err.Error())
			return res.Format(outputFmt)
		}
		res := result.Success(fmt.Sprintf("inbox %s cleaned", inboxID))
		return res.Format(outputFmt)
	},
}

var inboxDeleteCmd = &cobra.Command{
	Use:   "delete <inbox-id>",
	Short: "Delete an inbox permanently",
	Long:  "Permanently delete the specified inbox and all its emails.",
	Args:  cobra.ExactArgs(1),
	RunE: func(cmd *cobra.Command, args []string) error {
		inboxID := args[0]
		if err := mailClient.DeleteInbox(inboxID); err != nil {
			res := result.Error(err.Error())
			return res.Format(outputFmt)
		}
		res := result.Success(fmt.Sprintf("inbox %s deleted", inboxID))
		return res.Format(outputFmt)
	},
}

func init() {
	inboxCreateCmd.Flags().IntVarP(&count, "count", "n", 1, "Number of inboxes to create")

	inboxCmd.AddCommand(inboxCreateCmd)
	inboxCmd.AddCommand(inboxListCmd)
	inboxCmd.AddCommand(inboxCleanCmd)
	inboxCmd.AddCommand(inboxDeleteCmd)
}
