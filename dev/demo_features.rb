#!/usr/bin/env ruby
# frozen_string_literal: true
require_relative 'demo/feature_suite'
%w[overview search display_rules columns triage compose markup filing_rules layouts themes].each do |name|
  require_relative "demo/features/#{name}"
end
Demo::Features.run(ARGV) if $PROGRAM_NAME == __FILE__
