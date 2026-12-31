// Stands in for GitHub's client library, written from how the MIT code calls it. It reaches no server.
const RequestType = new Proxy({}, { get: (_, name) => name });
const refuse = () => { throw new Error('GitHub Copilot is not part of this build'); };
class CAPIClient {
  // `.invalid` never resolves (RFC 2606): a URL built from one of these reaches nothing.
  dotcomAPIURL = 'https://github.invalid'; capiPingURL = 'https://copilot.invalid/_ping'; proxyBaseURL = 'https://proxy.invalid';
  originTrackerURL = 'https://origin.invalid'; copilotTelemetryURL = 'https://telemetry.invalid';
  updateDomains() { return {}; }
  async makeRequest(_o, m) { console.log('[stand-in] refused', String(m?.type)); return refuse(); }
  async createResponsesWebSocket() { return refuse(); }
}
module.exports = { RequestType, CAPIClient };
