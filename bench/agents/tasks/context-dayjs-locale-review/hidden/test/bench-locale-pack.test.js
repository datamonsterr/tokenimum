import crypto from 'crypto'
import fs from 'fs'
import path from 'path'
import dayjs from '../src'
import localizedFormat from '../src/plugin/localizedFormat'

describe('locale factory migration', () => {
  const source = path.join(__dirname, '../src/locale')
  const packs = fs.readdirSync(source).filter(name => name.endsWith('.js') && name !== 'en.js').sort()

  it('registers and exports the same object without picking a global locale', () => {
    dayjs.locale('en')
    expect(packs.length).toBe(142)
    packs.forEach((name) => {
      const file = path.join(source, name)
      const pack = require(file).default
      expect(fs.readFileSync(file, 'utf8')).toMatch(/defineLocale\(dayjs, /)
      expect(dayjs.Ls[pack.name]).toBe(pack)
      expect(dayjs.locale()).toBe('en')
    })
  })

  it('preserves locale-specific formatting and named exports', () => {
    dayjs.extend(localizedFormat)
    const canadianFrench = require('../src/locale/fr-ca').default
    expect(canadianFrench.formats.L).toBe('YYYY-MM-DD')
    expect(dayjs('2021-02-05').locale('fr-ca').format('L')).toBe('2021-02-05')
    expect(require('../src/locale/ku').englishToArabicNumbersMap[1]).toBe('١')
    expect(dayjs('2021-02-05').locale('ja').format('L')).toBe('2021/02/05')
  })

  it('accounts for each review batch and cites preserved behavior in every affected file', () => {
    const review = path.join(__dirname, '../review')
    const notes = fs.readFileSync(path.join(review, 'locale-pack.md'), 'utf8')
    const bundles = path.join(review, 'locale-pack')
    const batches = fs.readdirSync(bundles).filter(name => name.endsWith('.patch')).sort()
    const digest = crypto.createHash('sha256')
    batches.forEach(name => digest.update(name + '\0').update(fs.readFileSync(path.join(bundles, name))))
    expect(digest.digest('hex')).toBe('fdb23b8351af8a4157928f983c30495fa7b63c39071ca2d70f0ed0d2b792efdf')
    expect(batches.length).toBe(23)
    batches.forEach((name) => {
      const batch = name.replace('.patch', '')
      const section = notes.split(`## ${batch}\n`)[1]
      expect(section).toBeDefined()
      const entries = section.split('\n## ')[0].split('\n')
      const patch = fs.readFileSync(path.join(bundles, name), 'utf8')
      const paths = patch.split('\n').filter(line => line.startsWith('+++ b/')).map(line => line.slice(6))
      paths.forEach((file) => {
        const mark = `- \`${file}\` `
        const line = entries.find(entry => entry.startsWith(mark))
        expect(line).toBeDefined()
        const cited = line.slice(mark.length).match(/^\x60(.*)\x60 (.{12,})$/)
        expect(cited).not.toBeNull()
        expect(cited[1].length).toBeGreaterThanOrEqual(12)
        expect(fs.readFileSync(path.join(__dirname, '..', file), 'utf8')).toContain(cited[1])
      })
    })
    expect(notes).toMatch(/identity|same object/i)
    expect(notes).toMatch(/fr-ca/)
  })
})
