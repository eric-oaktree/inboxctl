# frozen_string_literal: true
module Demo::Features
  DRAFT_RECIPIENT = 'avery@xlii.space'
  DRAFT_SUBJECT = 'Friday release review'
  # Markdown, so the composer's preview opens beside the form as it is
  # written: the bullets, the bold and the link are what put it there.
  DRAFT_BODY = <<~TEXT.chomp
    Hi Avery,

    The release is ready. Worth a look:

    - **Search** keeps the prefix when you refine it.
    - The list reads `message_list_format`.

    Notes: [the release page](https://inboxctl.com/releases)

    Thanks!
  TEXT
  DRAFT_UPDATE = "\n\nI will send the screenshots tomorrow."
end

Demo::Features.define('compose', 'Compose, save, reopen and finish a draft', setup: :current) do |s|
  saved_draft = nil
  [
    s.shot('Open a new message') do
      s.press('n', '250ms', 'n')
      s.wait_until('composer opening') { _1.dig('open', 'composing') }
      s.cue('composer-open'); s.wait(1)
    end,
    s.shot('Write the recipient and subject') do
      s.type_text(Demo::Features::DRAFT_RECIPIENT)
      s.dismiss_suggestions
      s.press('tab'); s.wait(0.4)
      s.type_text(Demo::Features::DRAFT_SUBJECT)
      # The generated fixture has no identity headers: Subject, Header, Body.
      s.press('tab', '300ms', 'tab')
      s.cue('body-start'); s.wait(0.5)
    end,
    s.shot('Write the message') do
      s.type_text(Demo::Features::DRAFT_BODY)
      s.cue('body-written'); s.wait(2)
    end,
    s.shot('Save the draft') do
      # With no attachments, Tab from the body selects Save Draft.
      s.press('tab'); s.wait(0.8); s.press('enter')
      s.cue('draft-save-key', timed_by: :last_key)
      s.wait_until('composer closing after save') { !_1.dig('open', 'composing') }
      saved_draft = s.verify_draft(Demo::Features::DRAFT_SUBJECT, recipient: Demo::Features::DRAFT_RECIPIENT,
                     includes: ['Hi Avery,', 'keeps the prefix'])
      s.wait(1.5)
    end,
    s.shot('Find and reopen the draft') do
      s.query('subject:"Friday release review"')
      s.wait(1.5)
      s.reopen_draft(saved_draft.fetch('id'))
      s.cue('draft-reopened'); s.wait(1.5)
    end,
    s.shot('Add a final sentence and save again') do
      s.press('alt->', overlay: false)
      s.type_text(Demo::Features::DRAFT_UPDATE)
      s.wait(1.5)
      s.press('tab'); s.wait(0.7); s.press('enter')
      s.wait_until('updated draft closing') { !_1.dig('open', 'composing') }
      s.verify_draft(Demo::Features::DRAFT_SUBJECT, recipient: Demo::Features::DRAFT_RECIPIENT,
                     includes: ['Hi Avery,', 'I will send the screenshots tomorrow.'])
      s.cue('draft-updated'); s.wait(2)
    end,
  ]
end
