param namespaceName string
param publicKey string
param workerPublicKey string
param name string
param size string
param stopUtc string

module worker 'worker.bicep' = {
  name: 'worker'
  params: {
    name: name
    adminName: 'rexadmin'
    publicKey: publicKey
    workerPublicKey: workerPublicKey
    size: size
    stopUtc: stopUtc
  }
}

resource relay 'Microsoft.Relay/namespaces@2026-01-01' = {
  name: namespaceName
  location: resourceGroup().location
  sku: { name: 'Standard', tier: 'Standard' }
  properties: {
    minimumTlsVersion: '1.2'
  }
}

resource channel 'Microsoft.Relay/namespaces/hybridConnections@2026-01-01' = {
  parent: relay
  name: 'rexssh'
  properties: { requiresClientAuthorization: true }
}
