// Open load of scenario S5 (docs/architecture/performance.md): a fixed rate, whatever the latency.
//   k6 run -e URL=http://127.0.0.1:1888/ping?a=1 -e RATE=2000 -e DURATION=13s -e SUMMARY=out.json bench/open-load.k6.js
import http from 'k6/http';
import { check } from 'k6';

export const options = {
  summaryTrendStats: ['med', 'p(95)', 'p(99)', 'max'],
  scenarios: {
    open: {
      executor: 'constant-arrival-rate',
      rate: Number(__ENV.RATE),
      timeUnit: '1s',
      duration: __ENV.DURATION,
      preAllocatedVUs: 100,
      maxVUs: 400,
    },
  },
};

export default function () {
  const response = http.get(__ENV.URL);
  check(response, { 'status is 200': (r) => r.status === 200 });
}

export function handleSummary(data) {
  return { [__ENV.SUMMARY]: JSON.stringify(data) };
}
