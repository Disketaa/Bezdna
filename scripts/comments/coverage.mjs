/* Read-only source coverage inventory for the comment toolchain.
Prints scanned and excluded files with explicit exclusion reasons. */

import { discoverRepository, parseFile, summary } from "./scanner.mjs";
import { applyProtection } from "./protection.mjs";
import { groupComments } from "./config.mjs";

const discovery = discoverRepository();
const results = discovery.files.map((entry) => parseFile(entry.file, entry.language));
const comments = results.flatMap((result) => result.comments);
applyProtection(comments);
const blocks = groupComments(comments);

const byReason = {};
for (const entry of discovery.excluded) {
  if (!byReason[entry.reason]) byReason[entry.reason] = [];
  byReason[entry.reason].push(entry.file);
}

console.log(
  JSON.stringify(
    {
      mode: discovery.mode,
      scannedFiles: discovery.files.length,
      sourceBytes: discovery.sourceBytes,
      scannedComments: comments.length,
      logicalCommentBlocks: blocks.length,
      excludedFiles: discovery.excluded.length,
      excludedByReason: Object.fromEntries(
        Object.entries(byReason).map(([reason, files]) => [reason, { count: files.length, files }]),
      ),
      summary: summary(results),
    },
    null,
    2,
  ),
);
