# frozen_string_literal: true
module Demo::Features
  # The one HTML message in the demo bundle. Its subject is enough to find
  # it, and its body reaches the pane as markup instead of characters.
  HTML_QUERY = 'subject:Invoice'
  # Written above the quote, so the take shows Markdown and the rendered
  # preview of it side by side. Every construct here is one the renderer
  # turns into a tag: heading, list, strong, link.
  REPLY_BODY = <<~TEXT
    ## Before we pay

    Three corrections:

    - the **purchase order** number is missing from our copy
    - the cleaning line is billed quarterly this time
    - the registered address is the [new one](https://example.test/address)

  TEXT
  # What the saved reply has to carry, in the body as it was written.
  REPLY_MARKERS = ['## Before we pay', '**purchase order**', '[new one](https://example.test/address)'].freeze
end

Demo::Features.define('markup', 'Read HTML mail and answer it in Markdown', setup: :inbox) do |s|
  [
    s.shot('Open the HTML message') do
      s.query(Demo::Features::HTML_QUERY)
      s.press('shift-k', overlay: false)
      s.wait_until('the HTML message selected') { _1.dig('selected', 'id') }
      s.cue('html-shown'); s.wait(3)
    end,
    s.shot('Show the markup it was sent as') do
      s.press('m', '250ms', 'i')
      s.cue('source-shown'); s.wait(3.5)
      s.press('m', '250ms', 'i')
      s.wait(2)
    end,
    s.shot('Reply to it') do
      s.press('n', '250ms', 'r')
      s.wait_until('the composer opening') { _1.dig('open', 'composing') }
      # A reply to an HTML message quotes it as Markdown, so the preview
      # is up before a character is typed.
      s.cue('reply-open'); s.wait(2)
    end,
    s.shot('Write the reply in Markdown') do
      s.press('alt-<', overlay: false)
      s.type_text(Demo::Features::REPLY_BODY)
      s.cue('markdown-written'); s.wait(3)
    end,
    s.shot('Save the reply and check what was written') do
      # With no attachment on a reply, Tab from the body selects Save Draft.
      s.press('tab'); s.wait(0.8); s.press('enter')
      s.cue('draft-save-key', timed_by: :last_key)
      s.wait_until('the composer closing after save') { !_1.dig('open', 'composing') }
      s.verify_reply('Re: Invoice', includes: Demo::Features::REPLY_MARKERS)
      s.wait(2.5)
    end,
  ]
end
