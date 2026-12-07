import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const repoRoot = path.resolve(__dirname, '..', '..');

function readRepoFile(relativePath) {
  return fs.readFileSync(path.join(repoRoot, relativePath), 'utf8');
}

function readSkillsSources() {
  const files = ['crates/agents/src/skills.rs'];
  const skillsDir = path.join(repoRoot, 'crates/agents/src/skills');
  if (fs.existsSync(skillsDir)) {
    for (const entry of fs.readdirSync(skillsDir, { withFileTypes: true })) {
      if (entry.isFile() && entry.name.endsWith('.rs')) {
        files.push(`crates/agents/src/skills/${entry.name}`);
      }
    }
  }
  return files
    .map((file) => readRepoFile(file).replace(/\r\n/g, '\n'))
    .join('\n');
}

test('background skill installation uses the shared no-window command path', () => {
  const source = readSkillsSources();
  const start = source.indexOf('async fn run_skills_add');
  const end = source.indexOf('\n}\n', start);
  const implementation = source.slice(start, end);

  assert.notEqual(start, -1, 'run_skills_add must exist');
  assert.match(implementation, /new_hidden_tokio_command/);
  assert.doesNotMatch(implementation, /Command::new\(["']cmd(?:\.exe)?["']\)/);
});
