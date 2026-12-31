import { describe, expect, it } from 'vitest'
import {
  approvalClock,
  approvalSource,
  approvalSummary,
  budgetWait,
  delegateWho,
  minutes,
} from './approval-model'

describe('budgetWait', () => {
  const args = {
    middleware: 'token_budget',
    reason: 'This run used 150 tokens of 100.',
    scope: 'tree',
    used: 1500,
    limit: 1000,
    costUsd: 0.25,
    allowTokens: 500,
  }

  it('reads a budget wait and its numbers', () => {
    expect(budgetWait('continue_run', args)).toEqual({
      scope: 'tree',
      used: 1500,
      limit: 1000,
      costUsd: 0.25,
      allowTokens: 500,
    })
    expect(
      budgetWait('continue_run', { ...args, costUsd: null, allowTokens: 0 })
    ).toMatchObject({ costUsd: null, allowTokens: 1 })
  })

  it('is nothing for other pauses and tools', () => {
    expect(budgetWait('continue_run', { reason: 'Spend $5?' })).toBeNull()
    expect(budgetWait('shell', args)).toBeNull()
    expect(
      budgetWait('continue_run', { middleware: 'token_budget' })
    ).toBeNull()
  })

  it('says used of limit in the summary', () => {
    expect(approvalSummary('continue_run', args)).toEqual({
      key: 'budgetTree',
      values: { used: '1,500', limit: '1,000' },
    })
  })
})

describe('approvalSummary', () => {
  it.each([
    [
      'shell',
      { cmd: 'git push origin main' },
      'shell',
      { cmd: 'git push origin main' },
    ],
    // A coding CLI's call over ACP: the command sits under `input`
    [
      'shell',
      {
        title: 'Run staging cleanup script',
        input: {
          command: 'bash scripts/cleanup-staging.sh',
          description: 'Run staging cleanup script',
        },
      },
      'shell',
      { cmd: 'bash scripts/cleanup-staging.sh' },
    ],
    [
      'write_file',
      { input: { file_path: '/agent/workdir/a.ts', content: 'x' } },
      'writeFile',
      { path: '/agent/workdir/a.ts' },
    ],
    ['write_file', { path: 'notes.md' }, 'writeFile', { path: 'notes.md' }],
    ['read_file', { path: 'a.txt' }, 'readFile', { path: 'a.txt' }],
    ['list_dir', {}, 'listDir', { path: '.' }],
    [
      'delegate_to_agent',
      { capability: 'summarize' },
      'delegate',
      { capability: 'summarize' },
    ],
    [
      'nandi_save_artifact',
      { kind: 'agent', id: 'inbox-summary' },
      'saveArtifact',
      { kind: 'agent', id: 'inbox-summary' },
    ],
    [
      'nandi_save_artifact',
      { kind: 'trigger', trigger: { name: 'Every Monday' } },
      'saveArtifact',
      { kind: 'trigger', id: 'Every Monday' },
    ],
    ['continue_run', { reason: 'Spend $5?' }, 'pause', { reason: 'Spend $5?' }],
    [
      'pilot_browser__browser_hand_over',
      { site: 'x.com', summary: 'Launch post', draft: 'Hi' },
      'handOver',
      { site: 'x.com', summary: 'Launch post' },
    ],
    [
      'pilot_browser__setup',
      { reason: 'Check the order' },
      'pilotSetup',
      { pilot: 'Browser', reason: 'Check the order' },
    ],
    [
      'pilot_browser-headless__setup',
      {},
      'pilotSetup',
      { pilot: 'Browser (headless)', reason: '' },
    ],
    [
      'request_pilot',
      {
        pilot: 'browser-headless',
        reason: 'Read the docs',
        agent: 'news-writer',
        pilotName: 'Browser (headless)',
      },
      'requestPilot',
      {
        agent: 'News Writer',
        pilot: 'Browser (headless)',
        reason: 'Read the docs',
      },
    ],
    [
      'settings_change',
      {
        section: 'appearance',
        reason: 'Easier at night',
        before: { theme: 'light' },
        after: { theme: 'dark' },
      },
      'settingsAppearance',
      { reason: 'Easier at night' },
    ],
    ['settings_change', { section: 'models' }, 'settingsModels', { reason: '' }],
    ['settings_change', { section: 'budget' }, 'settingsBudget', { reason: '' }],
    ['settings_change', { section: 'trust' }, 'settingsOther', { reason: '' }],
    [
      'github__create_issue',
      {},
      'connector',
      { connector: 'github', tool: 'create_issue' },
    ],
    [
      'github__post_review',
      { url: 'acme/web#12', body: 'LGTM' },
      'postReview',
      { url: 'acme/web#12' },
    ],
    [
      'aws__batch_restart',
      { job_id: 'j-1', reason: 'OOM' },
      'batchRestart',
      { job: 'j-1' },
    ],
    [
      'aws__ecs_redeploy',
      { cluster: 'prod', service: 'api', reason: 'stuck' },
      'ecsRedeploy',
      { service: 'api', cluster: 'prod' },
    ],
    [
      'aws_call',
      { service: 'ec2', action: 'TerminateInstances', region: 'us-east-1' },
      'awsCall',
      { action: 'ec2:TerminateInstances', region: 'us-east-1' },
    ],
    ['mystery', {}, 'other', { tool: 'mystery' }],
  ])('%s', (tool, args, key, values) => {
    expect(approvalSummary(tool, args)).toEqual({ key, values })
  })

  it('says whether a proposed playbook is new or replaces one', () => {
    const args = { name: 'pay-bills', body: '1. Pay.' }
    expect(approvalSummary('skill_propose', args)).toEqual({
      key: 'proposePlaybook',
      values: { name: 'pay-bills' },
    })
    expect(
      approvalSummary('skill_propose', { ...args, current: { body: 'x' } })
    ).toEqual({ key: 'updatePlaybook', values: { name: 'pay-bills' } })
  })

  it('keeps the sentence to one short line', () => {
    const summary = approvalSummary('shell', {
      cmd: `echo\n${'x'.repeat(300)}`,
    })
    expect(summary.values.cmd).not.toContain('\n')
    expect(summary.values.cmd?.length).toBe(121)
  })
})

describe('approvalClock', () => {
  it('counts down to a deadline', () => {
    expect(approvalClock(1000, 0, 61_000)).toEqual({
      kind: 'expiresIn',
      ms: 60_000,
    })
  })

  it('is expired once the deadline passed', () => {
    expect(approvalClock(5000, 0, 5000)).toEqual({ kind: 'expired' })
  })

  it('says how long it waited without a deadline', () => {
    expect(approvalClock(90_000, 30_000, null)).toEqual({
      kind: 'waiting',
      ms: 60_000,
    })
  })

  it('rounds to whole minutes, at least one', () => {
    expect(minutes(10_000)).toBe(1)
    expect(minutes(12 * 60_000 + 20_000)).toBe(12)
  })
})

describe('delegation approvals', () => {
  const args = {
    capability: 'review-pr',
    target: 'i-lena/pr-reviewer',
    input: { text: 'Please review https://github.com/acme/web/pull/7' },
  }

  it('say who it goes to and what it asks', () => {
    const summary = approvalSummary('delegate_to_agent', args)
    expect(summary.key).toBe('delegateTo')
    expect(summary.values).toMatchObject({
      capability: 'review-pr',
      instance: 'i-lena',
      agent: 'pr-reviewer',
      text: 'Please review https://github.com/acme/web/pull/7',
    })
  })

  it("names the person, and their agent unless it's their gateway", () => {
    const name = (instance: string) =>
      instance === 'i-lena' ? 'Lena Fischer' : undefined
    const label = (agent: string) => agent.toUpperCase()
    const { values } = approvalSummary('delegate_to_agent', args)
    expect(delegateWho(values, name, label)).toBe('Lena Fischer · PR-REVIEWER')
    const gateway = approvalSummary('delegate_to_agent', {
      ...args,
      target: 'i-lena/gateway',
    })
    expect(delegateWho(gateway.values, name, label)).toBe('Lena Fischer')
    const stranger = approvalSummary('delegate_to_agent', {
      ...args,
      target: 'i-zed/gateway',
    })
    expect(delegateWho(stranger.values, name, label)).toBe('i-zed')
  })

  it('say which email or event the work came from', () => {
    const from = 'Acme billing, 2026-12-03, Invoice 42'
    expect(approvalSource('delegate_to_agent', { ...args, source: from })).toBe(
      from
    )
    expect(approvalSource('delegate_to_agent', args)).toBeNull()
    expect(approvalSource('shell', { source: from })).toBeNull()
  })
})
