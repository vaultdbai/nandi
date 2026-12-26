import { describe, expect, it } from 'vitest'
import { AWS_CALL_TOOL, parseAwsCall } from './aws-call-model'

const CARD = {
  title: 'Run AWS ec2:TerminateInstances in us-east-1',
  agent: 'ops',
  service: 'ec2',
  action: 'TerminateInstances',
  region: 'us-east-1',
  resource: 'arn:aws:ec2:us-east-1:123456789012:instance/i-1 (+1 more)',
  resources: [
    'arn:aws:ec2:us-east-1:123456789012:instance/i-1',
    'arn:aws:ec2:us-east-1:123456789012:instance/i-2',
  ],
  params: 'InstanceId.1=i-1, InstanceId.2=i-2, ClientToken=(hidden)',
  paramRows: [
    { name: 'InstanceId.1', value: 'i-1' },
    { name: 'InstanceId.2', value: 'i-2' },
    { name: 'ClientToken', value: '(hidden)' },
    { value: 'no name' },
  ],
  headers: { 'x-amz-acl': 'private' },
  run: 'r1',
  unattended: true,
  otherRuns: ['r0'],
}

describe('parseAwsCall', () => {
  it('reads the card the endpoint sends', () => {
    const call = parseAwsCall(AWS_CALL_TOOL, CARD)
    expect(call).toEqual({
      service: 'ec2',
      action: 'TerminateInstances',
      region: 'us-east-1',
      resource: CARD.resource,
      resources: CARD.resources,
      params: [
        { name: 'InstanceId.1', value: 'i-1' },
        { name: 'InstanceId.2', value: 'i-2' },
        { name: 'ClientToken', value: '(hidden)' },
      ],
      paramsText: CARD.params,
      headers: [{ name: 'x-amz-acl', value: 'private' }],
      unattended: true,
      otherRuns: ['r0'],
    })
  })

  it('is calm about a card with only the basics', () => {
    const call = parseAwsCall(AWS_CALL_TOOL, {
      service: 's3',
      action: 'PutObject',
      region: 'eu-west-1',
    })
    expect(call).toMatchObject({
      resource: null,
      resources: [],
      params: [],
      headers: [],
      unattended: false,
      otherRuns: [],
    })
  })

  it('is no AWS call for other tools or broken cards', () => {
    expect(parseAwsCall('shell', CARD)).toBeNull()
    expect(parseAwsCall(AWS_CALL_TOOL, null)).toBeNull()
    expect(parseAwsCall(AWS_CALL_TOOL, { service: 'ec2' })).toBeNull()
  })
})
