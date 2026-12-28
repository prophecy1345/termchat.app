# ADR-105: Релизы уходят в Google Play из CI

Статус: **принято** 2026-12-28 (владелец). English version: [105-google-play-upload.md](105-google-play-upload.md). Опирается на [ADR-016](016-rsa-release-key.ru.md).

## Контекст

После каждого релиза владелец скачивает AAB и вручную загружает его в Play Console вместе с описанием. У Google для этого есть Google Play Developer API: он принимает сборку, описание и канал и применяет их вместе.

Для API нужен аккаунт Google с правом выпускать приложение. Что может CI, то сможет и тот, кто захватит CI, поэтому это решение по безопасности.

## Решение

### 1. Отдельный workflow, после публикации релиза

`.github/workflows/play.yml` запускается, когда релиз на GitHub опубликован, на его теге. Он ничего не собирает. Он скачивает AAB этого релиза, сверяет его с `SHA256SUMS` и проверяет аттестацию: собран в `release.yml`, из этого тега. Затем `scripts/play-upload.sh` отправляет его в production с описанием из `fastlane/metadata/android/en-US/changelogs/<versionCode>.txt`. Ключ подписи здесь не используется.

Вручную он запускается на теге, по умолчанию черновиком: `gh workflow run play.yml --ref v0.102.0 -f status=draft`.

### 2. Каждую загрузку подтверждает владелец

Задание идёт через окружение GitHub `google-play`: владелец в обязательных проверяющих, только теги `v*`, администраторы не могут обойти правило. Без подтверждения доступа к Google задание не получает.

### 3. Без хранимого ключа

GitHub подтверждает Google, для какого репозитория, окружения и тега идёт задание (Workload Identity Federation), и получает токен на 20 минут, только для Android Publisher API. Файла с ключом, который мог бы утечь, нет. Google проверяет три вещи: номер репозитория (имя можно перехватить, номер нельзя), окружение и то, что это тег `v*`.

У сервисного аккаунта Google нет ролей в Google Cloud. В Play Console он может выпускать termchat.app, и больше ничего: ни финансов, ни других приложений, ни пользователей.

### 4. Всё или ничего

Google применяет изменения последним запросом. Сбой до него ничего не меняет, и задание можно запустить снова. Сборка, которая там уже есть после черновика, берётся, только если её SHA-256 тот же.

## Чего это не решает

- Тот, кто управляет аккаунтом владельца на GitHub, может подтвердить задание. Ему всё равно нужен файл, подписанный нашим ключом и аттестованный `release.yml`; с этим аккаунтом до ключа можно добраться через изменённый workflow, как и сегодня. Новое в том, что для Play ему больше не нужен аккаунт Google.
- Проверка Google остаётся. Если прошлый выпуск ещё на проверке, Google отменяет её и начинает с новым. Вместе с ним на проверку уйдут и другие изменения, ожидающие в Play Console.
- Если во время работы задания что-то поменять в Play Console, оно завершится ошибкой. Его нужно запустить снова.
- В прочитанных документах Google не сказано прямо, что этот API принимает вход без ключа. Токен там обычный, сервисного аккаунта, поэтому должен. Это покажет первый запуск, черновиком.

## Что не выбрано

- **Ключ сервисного аккаунта в секретах GitHub.** Настроить проще, но он действует, пока его не отзовут, и утечка не будет заметна. Если вход без ключа не заработает, вопрос вернётся к владельцу, а не решится сам.
- **Готовое действие для загрузки или fastlane.** Больше чужого кода рядом с токеном. Скрипт — около 60 строк на `curl` и `jq`. Новая зависимость одна, действие `auth` от самого Google, закреплено по коммиту.
- **Загрузка с Mac владельца.** Там понадобится ключ или вход.
- **Загрузка без подтверждения.** Одно нажатие — небольшая цена за выпуск, который нельзя забрать назад.

## Настройка, один раз, владельцем

В [Cloud Shell](https://shell.cloud.google.com), ставить ничего не нужно. Имя проекта должно быть свободно во всём Google Cloud, поэтому измените его, если занято.

```sh
P=termchat-play
gcloud projects create $P
gcloud services enable androidpublisher.googleapis.com iamcredentials.googleapis.com sts.googleapis.com --project=$P
gcloud iam service-accounts create play-upload --project=$P
gcloud iam workload-identity-pools create github --project=$P --location=global
gcloud iam workload-identity-pools providers create-oidc termchat --project=$P --location=global \
  --workload-identity-pool=github --issuer-uri=https://token.actions.githubusercontent.com \
  --attribute-mapping="google.subject=assertion.sub,attribute.repository_id=assertion.repository_id" \
  --attribute-condition="assertion.repository_id == '1420427181' && assertion.environment == 'google-play' && assertion.ref.startsWith('refs/tags/v')"
N=$(gcloud projects describe $P --format='value(projectNumber)')
gcloud iam service-accounts add-iam-policy-binding play-upload@$P.iam.gserviceaccount.com --project=$P \
  --role=roles/iam.workloadIdentityUser \
  --member="principalSet://iam.googleapis.com/projects/$N/locations/global/workloadIdentityPools/github/attribute.repository_id/1420427181"
echo "PLAY_IDENTITY_PROVIDER = projects/$N/locations/global/workloadIdentityPools/github/providers/termchat"
echo "PLAY_SERVICE_ACCOUNT = play-upload@$P.iam.gserviceaccount.com"
```

Именно в этом порядке: окружение, которого ещё нет, создалось бы без правила о подтверждении.

1. **Play Console**, Users and permissions, Invite new users: адрес сервисного аккаунта. В App permissions выберите только termchat.app, а там право выпускать в production. Прав на весь аккаунт не давать.
2. **GitHub**, Settings, Environments, `google-play`: Required reviewers — вы сами; «Prevent self-review» не включать, иначе подтвердить будет некому; «Allow administrators to bypass» выключить; Deployment branches and tags — правило для **тегов** `v*`.
3. **GitHub**, Settings, Secrets and variables, Actions, Variables: две строки, напечатанные выше. Они не секретны. Пока первой нет, задание не запускается.

Первый релиз с этим workflow пробуем вручную черновиком, до подтверждения автоматического запуска: черновик должен появиться в Play Console с верной версией и описанием, и он никому не отправляется.

## Поправка 1: вопрос приходит в termchat.app

Принята 2026-12-28 (владелец). Подтверждение из раздела 2 остаётся, меняется место, где владелец его даёт.

`scripts/play-approve.sh <тег> <draft|completed>` запускается на Mac владельца последним шагом релиза. Он находит ожидающий запуск, сам проверяет хеш и аттестацию AAB и отправляет версию, статус и описание выпуска через `termchat ask` проверенному контакту владельца.

- **Yes** подтверждает запуск на GitHub. Когда он закончится, итог придёт сообщением.
- **No** отклоняет запуск.
- **Нет ответа за час** или любой сбой до ответа ничего не меняет: запуск ждёт, и кнопка на GitHub работает как раньше.

Тег и статус записаны в имени запуска, и скрипт продолжает, только если ожидающий запуск с нужным именем ровно один. Поэтому «да» черновику не может подтвердить загрузку в production.

Что это значит:

- Ответить может тот, у кого в руках разблокированный телефон владельца. Раньше для этого нужен был аккаунт GitHub. Ответить можно только на вопрос, который задал Mac, о файле, который уже опубликован и подписан.
- Скрипт пользуется входом в GitHub, который на Mac уже есть, новых прав никто не получает. С этим входом запуск можно подтвердить и не спрашивая телефон, со скриптом или без него: вопрос — это удобство, а не второй замок.
- Вопрос и описание идут со сквозным шифрованием. В них нет ничего, что не опубликовано вместе с релизом.

Не выбрано: то же самое на VPS, там пришлось бы хранить токен GitHub с доступом к репозиторию.
