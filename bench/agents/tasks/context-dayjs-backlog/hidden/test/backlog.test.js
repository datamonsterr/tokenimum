function loadDayjs(...plugins) {
  const dayjs = require('../src').default
  plugins.forEach((name) => dayjs.extend(require(`../src/plugin/${name}`).default))
  return dayjs
}

beforeEach(() => jest.resetModules())

it('keeps a failed timestamp invalid through a zone change', () => {
  const dayjs = loadDayjs('utc', 'timezone')
  expect(dayjs('missing timestamp').tz('Asia/Kathmandu').isValid()).toBe(false)
  expect(dayjs.tz('missing timestamp', 'Asia/Kathmandu').isValid()).toBe(false)
})

it('preserves an unrecognized one-letter year marker when formatting a date', () => {
  const dayjs = loadDayjs()
  expect(dayjs('2037-06-03').format('YYYY [grade] Y')).toBe('2037 grade Y')
})

it('keeps sibling formats when overriding one regional format', () => {
  const dayjs = loadDayjs('localizedFormat', 'updateLocale')
  require('../src/locale/de')
  const date = dayjs('2031-07-08T18:25').locale('de')
  const originalTime = date.format('LT')
  dayjs.updateLocale('de', { formats: { L: 'YYYY/MM/DD' } })
  expect([date.format('L'), date.format('LT')]).toEqual(['2031/07/08', originalTime])
})

it('interprets negative-year UTC fields in UTC', () => {
  const dayjs = loadDayjs('negativeYear', 'utc')
  const expected = new Date(0)
  expected.setUTCFullYear(-1732, 6, 8)
  expected.setUTCHours(13, 45, 0, 0)
  expect(dayjs.utc('-1732-07-08T13:45:00').valueOf()).toBe(expected.valueOf())
})

it('decodes a quarter in a user supplied input mask', () => {
  const dayjs = loadDayjs('customParseFormat')
  expect(dayjs('2032/Q3', 'YYYY/[Q]Q').format('YYYY-MM-DD')).toBe('2032-07-01')
})

it('returns zero for an omitted duration unit', () => {
  const dayjs = loadDayjs('duration')
  expect(dayjs.duration({ minutes: 17 }).hours()).toBe(0)
})

it('finds the latest reading among absent and present samples', () => {
  const dayjs = loadDayjs('minMax')
  const morning = dayjs('2037-01-09T08:00')
  const evening = dayjs('2037-01-09T17:50')
  expect(dayjs.max([null, morning, null, evening])).toBe(evening)
})

it('leaves the source timestamp intact when reading its day of year', () => {
  const dayjs = loadDayjs('badMutable', 'dayOfYear')
  const date = dayjs('2032-03-01T10:45')
  const timestamp = date.valueOf()
  expect([date.dayOfYear(), date.valueOf()]).toEqual([61, timestamp])
})

it('elides the Italian article before the singular hour', () => {
  const dayjs = loadDayjs('relativeTime')
  require('../src/locale/it')
  const start = dayjs('2033-02-20T10:15').locale('it')
  expect(start.from(start.add(61, 'minute'))).toBe("un'ora fa")
})

it('uses the Australian ordinal exception for the twelfth day', () => {
  const dayjs = loadDayjs('advancedFormat')
  require('../src/locale/en-au')
  expect(dayjs('2032-06-12').locale('en-au').format('Do')).toBe('12th')
})

it('uses Khmer day-period labels for a Khmer date', () => {
  const dayjs = loadDayjs()
  require('../src/locale/km')
  const periods = [8, 18].map((hour) => dayjs('2033-04-16').hour(hour).locale('km').format('A'))
  expect(periods).toEqual(['ព្រឹក', 'ល្ងាច'])
})

it('treats a database null as an invalid date with record inputs enabled', () => {
  const dayjs = loadDayjs('objectSupport')
  expect(dayjs(null).isValid()).toBe(false)
})
