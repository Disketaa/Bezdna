$tracks = @(
    @{artist="The Beatles"; title="Yesterday"; expected="eng"; cat="english"; mbid="68587cf9-5c07-47fa-ab8d-59dd8bd47ce5"},
    @{artist="Queen"; title="Bohemian Rhapsody"; expected="eng"; cat="english"; mbid=$null},
    @{artist="Kino"; title="Gruppa krovi"; expected="rus"; cat="russian"; mbid=$null},
    @{artist="Ryuichi Sakamoto"; title="Merry Christmas Mr. Lawrence"; expected="jpn"; cat="japanese_instrumental"; mbid="acd61b96-a76c-4d83-9c25-bdc8c1659abc"},
    @{artist="Aphex Twin"; title="Windowlicker"; expected=""; cat="electronic_instrumental"; mbid="c62db75f-7464-4bdd-a2a3-33dda5895475"},
    @{artist="Daft Punk"; title="Around the World"; expected="eng"; cat="electronic_vocal"; mbid=$null},
    @{artist="Bjork"; title="Army of Me"; expected="eng"; cat="english"; mbid=$null},
    @{artist="Yoko Kanno"; title="Tank!"; expected=""; cat="japanese_instrumental"; mbid=$null},
    @{artist="Nujabes"; title="Feather"; expected=""; cat="japanese_instrumental"; mbid=$null},
    @{artist="Burial"; title="Archangel"; expected=""; cat="electronic_instrumental"; mbid=$null},
    @{artist="Rammstein"; title="Du Hast"; expected="deu"; cat="german"; mbid=$null},
    @{artist="Buena Vista Social Club"; title="Chan Chan"; expected="spa"; cat="spanish"; mbid=$null},
    @{artist="Anouar Brahem"; title="Le Pas du Chat Noir"; expected=""; cat="arabic_instrumental"; mbid=$null},
    @{artist="Max Richter"; title="On the Nature of Daylight"; expected=""; cat="classical_instrumental"; mbid=$null},
    @{artist="Ludovico Einaudi"; title="Nuvole Bianche"; expected=""; cat="italian_instrumental"; mbid=$null},
    @{artist="Radiohead"; title="Creep"; expected="eng"; cat="english"; mbid=$null},
    @{artist="Mitski"; title="Your Best American Girl"; expected="eng"; cat="english"; mbid=$null},
    @{artist="Tame Impala"; title="The Less I Know The Better"; expected="eng"; cat="english"; mbid=$null},
    @{artist="Bad Bunny"; title="Titi Me Pregunto"; expected="spa"; cat="spanish"; mbid=$null},
    @{artist="BTS"; title="Dynamite"; expected="eng"; cat="korean_english"; mbid=$null},
    @{artist="Billie Eilish"; title="bad guy"; expected="eng"; cat="english"; mbid=$null},
    @{artist="The Weeknd"; title="Blinding Lights"; expected="eng"; cat="english"; mbid=$null},
    @{artist="Taylor Swift"; title="Anti-Hero"; expected="eng"; cat="english"; mbid=$null},
    @{artist="Adele"; title="Hello"; expected="eng"; cat="english"; mbid=$null},
    @{artist="Explosions in the Sky"; title="Your Hand in Mine"; expected=""; cat="post_rock_instrumental"; mbid=$null},
    @{artist="Brian Eno"; title="Music for Airports"; expected=""; cat="ambient_instrumental"; mbid=$null},
    @{artist="Boards of Canada"; title="Roygbiv"; expected=""; cat="electronic_instrumental"; mbid=$null},
    @{artist="Four Tet"; title="She Moves She"; expected=""; cat="electronic_instrumental"; mbid=$null},
    @{artist="Flying Lotus"; title="Zodiac Shit"; expected=""; cat="electronic_instrumental"; mbid=$null},
    @{artist="Kraftwerk"; title="The Model"; expected="deu"; cat="german_english"; mbid=$null}
)

$results = @()
$i = 0

foreach ($track in $tracks) {
    $i++
    $mbid = $track.mbid
    $languages = $null
    $hasWorkRels = $false
    $searchTimeMs = 0
    $detailTimeMs = 0
    $errMsg = $null

    # If no MBID, search for it
    if (-not $mbid) {
        $searchQuery = "artist:" + $track.artist + " AND recording:" + $track.title
        $encodedQuery = [uri]::EscapeDataString($searchQuery)
        $searchUrl = "https://musicbrainz.org/ws/2/recording/?query=" + $encodedQuery + "&fmt=json&limit=1"

        $start = Get-Date
        $searchRaw = curl.exe -s --max-time 15 -H "User-Agent: Bezdna/1.0 (test@example.com)" $searchUrl 2>$null
        $searchElapsed = (Get-Date) - $start
        $searchTimeMs = [math]::Round($searchElapsed.TotalMilliseconds, 0)

        try {
            $searchParsed = $searchRaw | ConvertFrom-Json -ErrorAction Stop
            if ($searchParsed -and $searchParsed.recordings -and $searchParsed.recordings.Count -gt 0) {
                $mbid = $searchParsed.recordings[0].id
            }
        } catch {
            $errMsg = "Search parse error"
        }

        if (-not $mbid) {
            $errMsg = $errMsg + " No MBID"
        }
    }

    # Fetch detail with work-rels
    if ($mbid) {
        Start-Sleep -Milliseconds 1200
        $detailUrl = "https://musicbrainz.org/ws/2/recording/" + $mbid + "?fmt=json&inc=work-rels"
        $start2 = Get-Date
        $detailRaw = curl.exe -s --max-time 15 -H "User-Agent: Bezdna/1.0 (test@example.com)" $detailUrl 2>$null
        $detailElapsed = (Get-Date) - $start2
        $detailTimeMs = [math]::Round($detailElapsed.TotalMilliseconds, 0)

        try {
            $detailParsed = $detailRaw | ConvertFrom-Json -ErrorAction Stop
            if ($detailParsed.error) {
                $errMsg = "MB error: " + $detailParsed.error
            } elseif ($detailParsed.relations) {
                $hasWorkRels = $true
                $workLangs = @()
                foreach ($rel in $detailParsed.relations) {
                    if ($rel."target-type" -eq "work" -and $rel.work -and $rel.work.languages) {
                        foreach ($lang in $rel.work.languages) {
                            if (-not $workLangs.Contains($lang)) { $workLangs += $lang }
                        }
                    }
                }
                $languages = ($workLangs -join ",")
            }
        } catch {
            $errMsg = "Detail parse error"
        }
    }

    # Determine correctness
    $correct = "unknown"
    if ($null -ne $languages -and $languages -ne "") {
        if ($track.expected -eq "") {
            $correct = "unexpected_lang_for_instrumental"
        } elseif ($languages -eq $track.expected) {
            $correct = "correct"
        } else {
            $correct = "wrong_lang"
        }
    } elseif ($track.expected -eq "") {
        $correct = "correct_no_lang"
    } else {
        $correct = "missing_lang"
    }

    $results += [pscustomobject]@{
        artist = $track.artist
        title = $track.title
        category = $track.cat
        expected = $track.expected
        mbid = $mbid
        languages = $languages
        hasWorkRels = $hasWorkRels
        correct = $correct
        searchTimeMs = $searchTimeMs
        detailTimeMs = $detailTimeMs
        error = $errMsg
    }

    Write-Host ("[{0}/{1}] {2} - {3} | {4} | MBID: {5} | Langs: {6} | Correct: {7} | Search: {8}ms | Detail: {9}ms" -f $i, $tracks.Count, $track.artist, $track.title, $track.cat, $mbid, $languages, $correct, $searchTimeMs, $detailTimeMs)

    Start-Sleep -Milliseconds 1200
}

$results | Export-Csv -Path "C:\Users\134E~1\AppData\Local\Temp\kilo\mb_lang_results.csv" -NoTypeInformation -Encoding utf8

$total = $results.Count
$withLangs = ($results | Where-Object { $_.languages -ne $null -and $_.languages -ne "" }).Count
$withoutLangs = ($results | Where-Object { $_.languages -eq $null -or $_.languages -eq "" }).Count
$errors = ($results | Where-Object { $_.error -ne $null }).Count
$correct = ($results | Where-Object { $_.correct -eq "correct" -or $_.correct -eq "correct_no_lang" }).Count

Write-Host ""
Write-Host "=== MUSICBRAINZ work-rels RESULTS ==="
Write-Host ("Total: {0}" -f $total)
Write-Host ("With languages: {0}" -f $withLangs)
Write-Host ("Without languages: {0}" -f $withoutLangs)
Write-Host ("Errors: {0}" -f $errors)
Write-Host ("Coverage (languages found): {0}%" -f [math]::Round(($withLangs / $total) * 100, 1))
Write-Host ("Correctly identified: {0}/{1} ({2}%)" -f $correct, $total, [math]::Round(($correct / $total) * 100, 1))
Write-Host ""
Write-Host "=== BY CATEGORY ==="
$categories = $results | Group-Object category
foreach ($c in $categories) {
    $with = ($c.Group | Where-Object { $_.languages -ne $null -and $_.languages -ne "" }).Count
    $total = $c.Group.Count
    $corr = ($c.Group | Where-Object { $_.correct -eq "correct" -or $_.correct -eq "correct_no_lang" }).Count
    Write-Host ("{0}: {1}/{2} langs ({3}%), {4}/{5} correct ({6}%)" -f $c.Name, $with, $total, [math]::Round(($with / $total) * 100, 1), $corr, $total, [math]::Round(($corr / $total) * 100, 1))
}