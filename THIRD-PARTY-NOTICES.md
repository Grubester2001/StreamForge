# Third-party notices

StreamForge includes code from the projects below. Each keeps its own
license, reproduced or linked here as that license requires.

## TwitchAdSolutions (`vaft`)

The Twitch ad blocker (`src/twitch_adblock/` and
`src/platform/twitch/adblock.js`) is a port of the `vaft` script from
<https://github.com/pixeltris/TwitchAdSolutions>, used under the MIT License:

```text
MIT License

Copyright (c) 2020-present TwitchAdSolutions Contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## adblock-rust

The filter-list blocker (`src/blocklist/`) uses Brave's `adblock` crate,
<https://github.com/brave/adblock-rust>, unmodified, under the Mozilla
Public License 2.0 (<https://mozilla.org/MPL/2.0/>). Its source code is
available at that address.

The filter lists themselves (EasyList, EasyPrivacy, uBlock Origin's lists)
are not part of StreamForge. The app downloads them from their publishers
when it runs, and they remain under their own licenses.

## ImprovedTube

`extensions/improvedtube/` holds unmodified files of ImprovedTube from
<https://github.com/code-charity/youtube>. Its license is in
`extensions/improvedtube/LICENSE`, which is embedded in the app and unpacked
next to the extension files. Contributions to it are under GNU AGPL-3.0.

## SponsorBlock

`extensions/sponsorblock/` holds the unmodified files of SponsorBlock
release 6.1.7 (`ChromeExtension.zip`), by Ajay Ramachandran and
contributors. It is licensed under the GNU General Public License v3.0; the
license text is in `extensions/sponsorblock/LICENSE`, which is embedded in
the app and unpacked next to the extension files. The complete source code
of this release is available at
<https://github.com/ajayyy/SponsorBlock/releases/tag/6.1.7>.

## BetterTTV

BetterTTV is not distributed with StreamForge. When the user switches it on,
the app downloads its official release from
<https://github.com/night/betterttv/releases> onto that computer, and it
remains under its own license.
