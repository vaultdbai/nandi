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
    { name: 'UserData', value: 'echo ok', cutChars: 120 },
    { value: 'no name' },
  ],
  moreParamRows: 12,
  moreResources: 3,
  fullRequest: 'POST /\nInstanceId.1=i-1',
  fullRequestCutChars: 9,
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
      moreResources: 3,
      params: [
        { name: 'InstanceId.1', value: 'i-1', cutChars: 0 },
        { name: 'InstanceId.2', value: 'i-2', cutChars: 0 },
        { name: 'ClientToken', value: '(hidden)', cutChars: 0 },
        { name: 'UserData', value: 'echo ok', cutChars: 120 },
      ],
      moreParams: 12,
      paramsText: CARD.params,
      fullRequest: CARD.fullRequest,
      fullRequestCutChars: 9,
      headers: [{ name: 'x-amz-acl', value: 'private', cutChars: 0 }],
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
      moreResources: 0,
      params: [],
      moreParams: 0,
      fullRequest: '',
      fullRequestCutChars: 0,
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
