-- SPDX-License-Identifier: BUSL-1.1
-- A pandoc filter for ci/spec-pdf.sh, which joins the spec's documents into one PDF with
-- --file-scope: pandoc wraps each document in a Div whose id is its path, and prefixes each
-- heading's id with it. This filter
--   - points each link to a spec document, or a heading in one, at where it sits in the PDF;
--   - points each link outside spec/ at the file on GitHub, under the metadata `repo_blob`;
--   - draws GitHub's ```math blocks as display math, and wraps long lines of code;
--   - lets a table too wide for the page wrap its cells;
--   - starts each document on a new page.

local repo_blob = 'https://github.com/goldenwitch/portal/blob/main'

-- The Div id pandoc gives a document: `steps/01-mint-community.md` is
-- `steps__01-mint-communitymd`.
local function document_id(path)
  return (path:gsub('/', '__'):gsub('%.', ''))
end

-- The directory, under spec/, of the document a Div id names.
local function directory_of(id)
  local parts = {}
  for part in (id .. '__'):gmatch('(.-)__') do
    parts[#parts + 1] = part
  end
  parts[#parts] = nil
  return table.concat(parts, '/')
end

-- `path` with its `.` and `..` segments resolved.
local function normalize(path)
  local parts = {}
  for part in path:gmatch('[^/]+') do
    if part == '..' then
      parts[#parts] = nil
    elseif part ~= '.' then
      parts[#parts + 1] = part
    end
  end
  return table.concat(parts, '/')
end

local function relink(directory)
  return {
    Link = function(link)
      local target = link.target
      if target:match('^%a[%w+.-]*:') then
        return nil
      end
      local path, fragment = target:match('^([^#]*)#?(.*)$')
      if path == '' then
        -- A heading in the same document, which --file-scope already prefixed.
        return nil
      end
      local full = normalize('spec/' .. directory .. '/' .. path)
      local inside = full:match('^spec/(.+%.md)$')
      if inside then
        local id = document_id(inside)
        if fragment ~= '' then
          id = id .. '__' .. fragment
        end
        link.target = '#' .. id
      else
        link.target = repo_blob .. '/' .. full .. (fragment ~= '' and '#' .. fragment or '')
      end
      return link
    end,
  }
end

-- Characters of body text on one line of the page, near enough.
local LINE = 95

-- A table too wide for the page wraps its cells: each column takes a share of the line by its
-- longest cell, and at least room for its longest word. GitHub's tables carry no widths, and a
-- table without them never wraps.
local function fit_table(tbl)
  local longest, word = {}, {}
  local function measure(rows)
    for _, row in ipairs(rows) do
      for column, cell in ipairs(row.cells) do
        local text = pandoc.utils.stringify(cell.contents)
        longest[column] = math.max(longest[column] or 0, utf8.len(text) or #text)
        for each in text:gmatch('%S+') do
          word[column] = math.max(word[column] or 0, utf8.len(each) or #each)
        end
      end
    end
  end
  measure(tbl.head.rows)
  for _, body in ipairs(tbl.bodies) do
    measure(body.body)
  end
  local total = 0
  for column = 1, #tbl.colspecs do
    longest[column] = math.max(longest[column] or 0, 1)
    total = total + longest[column]
  end
  if total <= LINE - 5 then
    return nil
  end
  -- Columns whose share would not fit their longest word take that much; the rest share
  -- what is left by their longest cell.
  local widths, fixed, rest = {}, 0, 0
  for column = 1, #tbl.colspecs do
    local least = ((word[column] or 1) + 2) / LINE
    if longest[column] / total < least then
      widths[column] = least
      fixed = fixed + least
    else
      rest = rest + longest[column]
    end
  end
  for column = 1, #tbl.colspecs do
    widths[column] = widths[column] or (1 - fixed) * longest[column] / rest
    tbl.colspecs[column] = { tbl.colspecs[column][1], widths[column] }
  end
  return tbl
end

-- A code block GitHub does not highlight wraps its long lines, as a highlighted one does by
-- ci/spec-pdf.tex.
local function code_block(block)
  if block.classes[1] == 'math' then
    return pandoc.Para({ pandoc.Math('DisplayMath', block.text) })
  end
  if #block.classes == 0 then
    return pandoc.RawBlock(
      'latex',
      '\\begin{Verbatim}[breaklines,breakanywhere]\n' .. block.text .. '\n\\end{Verbatim}'
    )
  end
end

function Pandoc(doc)
  if doc.meta.repo_blob then
    repo_blob = pandoc.utils.stringify(doc.meta.repo_blob)
  end
  local blocks = {}
  for _, block in ipairs(doc.blocks) do
    if block.t == 'Div' and block.identifier ~= '' then
      block = block:walk(relink(directory_of(block.identifier)))
      if #blocks > 0 then
        blocks[#blocks + 1] = pandoc.RawBlock('latex', '\\newpage')
      end
    end
    blocks[#blocks + 1] = block:walk({ CodeBlock = code_block, Table = fit_table })
  end
  doc.blocks = blocks
  return doc
end
