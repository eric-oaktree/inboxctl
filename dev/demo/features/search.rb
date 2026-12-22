# frozen_string_literal: true
Demo::Features.define('search', 'Search, refine and inspect the results') do |s|
  [
    s.shot('Search for GitHub notifications') do
      s.query(Demo::Features::GITHUB, minimum: 8); s.wait(3)
    end,
    s.shot('Refine to failed runs') do
      s.query("#{Demo::Features::GITHUB} subject:\"Run failed\"")
      s.cue('refined-results'); s.wait(3)
    end,
    s.shot('Read a result') do
      s.press('alt-j', '400ms', 'alt-j'); s.wait(2)
    end,
    # The list this leaves on screen is what the next two chapters
    # restyle, so the take stops on the broadened results: a chapter that
    # went back to the inbox here would have to type this search again.
    s.shot('Broaden the search') do
      s.query(Demo::Features::GITHUB, minimum: 8); s.wait(3)
    end,
  ]
end
